//! Authoritative instance records, identity, snapshots, and terminal history.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard},
};

use async_lock::Mutex as AsyncMutex;
use event_listener::Event;
use wasmtime::Engine;

use super::{
    Kernel,
    artifact::{Artifact, ArtifactId},
    calls::{Request, Target},
    slot::Slot,
};
use crate::{
    BehaviorPolicy, Error, LimitAllowance, Limits, Manifest, Result,
    package::{PackageId, PackageRegistration},
    profiler::ProfileContext,
};

/// An incarnation, not a reusable instance name. IDs are scoped to a kernel.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct InstanceId {
    pub(super) kernel: u64,
    pub(super) serial: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Initializing,
    Ready,
    Running,
    Stopping,
    Ended,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Termination {
    Clean,
    Faulted,
}

#[derive(Clone, Debug)]
pub struct InstanceSnapshot {
    pub id: InstanceId,
    pub name: String,
    pub phase: Phase,
    pub termination: Option<Termination>,
    /// An exported init/call/stop has not completed, including cooperative yields.
    /// Component instantiation is instead represented by `Phase::Initializing`.
    pub in_flight: bool,
    pub queued: usize,
    pub resource_handles: usize,
    pub last_error: Option<Error>,
}

pub(crate) struct Shared {
    pub(crate) engine: Engine,
    pub(crate) limits: Limits,
    pub(super) policy: Mutex<BehaviorPolicy>,
    pub(crate) allowance: Option<LimitAllowance>,
    pub(crate) profile: ProfileContext,
    pub(super) state: Mutex<State>,
    pub(super) lifecycle: AsyncMutex<()>,
    pub(super) changed: Arc<Event>,
}

pub(crate) struct State {
    pub(crate) kernel: u64,
    pub(super) serial: u64,
    pub(crate) artifacts: BTreeMap<ArtifactId, Artifact>,
    pub(crate) packages: BTreeMap<PackageId, PackageRegistration>,
    pub(super) instances: BTreeMap<InstanceId, Entry>,
    pub(super) history: VecDeque<InstanceId>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum InstanceOrigin {
    Wasm(ArtifactId),
    Host,
}

pub(super) struct Entry {
    pub(super) name: String,
    pub(super) origin: InstanceOrigin,
    pub(super) manifest: Manifest,
    pub(super) slot: Slot,
    pub(super) bindings: BTreeMap<String, Option<Target>>,
    pub(super) phase: Phase,
    pub(super) batch: u64,
    pub(super) reservation: Option<u64>,
    pub(super) in_flight: bool,
    pub(super) handles: usize,
    pub(super) termination: Option<Termination>,
    pub(super) last_error: Option<Error>,
    pub(super) queue: VecDeque<Request>,
    pub(super) worker: bool,
}

impl Kernel {
    pub fn snapshot(&self, id: InstanceId) -> Result<InstanceSnapshot> {
        let state = self.shared.state();
        let entry = state.instances.get(&id).ok_or(Error::UnknownInstance)?;
        Ok(InstanceSnapshot {
            id,
            name: entry.name.clone(),
            phase: entry.phase,
            termination: entry.termination,
            in_flight: entry.in_flight,
            queued: entry
                .queue
                .iter()
                .filter(|request| !request.completion.cancelled())
                .count(),
            resource_handles: entry.handles,
            last_error: entry.last_error.clone(),
        })
    }

    pub fn instances(&self) -> Vec<InstanceSnapshot> {
        let ids: Vec<_> = self.shared.state().instances.keys().copied().collect();
        ids.into_iter()
            .filter_map(|id| self.snapshot(id).ok())
            .collect()
    }

    /// Inspect a retained instance declaration, including an ended instance's history.
    /// This does not imply that the instance is currently usable.
    pub fn instance_manifest(&self, instance: InstanceId) -> Result<Manifest> {
        self.shared
            .state()
            .instances
            .get(&instance)
            .map(|entry| entry.manifest.clone())
            .ok_or(Error::UnknownInstance)
    }
}

impl Shared {
    pub(crate) fn policy(&self) -> MutexGuard<'_, BehaviorPolicy> {
        self.policy
            .lock()
            .expect("kernel policy poisoned by a host panic")
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .expect("kernel state poisoned by a host panic")
    }

    pub(crate) fn handles(&self, id: InstanceId, count: usize) {
        if let Some(entry) = self.state().instances.get_mut(&id) {
            entry.handles = count;
        }
    }

    pub(super) fn end(&self, id: InstanceId, error: Option<Error>) {
        let queue = {
            let mut state = self.state();
            let queue = if let Some(entry) = state.instances.get_mut(&id) {
                if entry.phase == Phase::Ended {
                    return;
                }
                entry.phase = Phase::Ended;
                entry.termination = Some(if error.is_some() {
                    Termination::Faulted
                } else {
                    Termination::Clean
                });
                // Diagnostics retain the category, not business error payloads.
                entry.last_error = error.map(|error| match error {
                    Error::Application(_) => Error::Application(Vec::new()),
                    other => other,
                });
                entry.handles = 0;
                entry.bindings.clear();
                std::mem::take(&mut entry.queue)
            } else {
                VecDeque::new()
            };
            if state.instances.contains_key(&id) {
                state.history.push_back(id);
            }
            queue
        };
        for request in queue {
            request.finish(Err(Error::Revoked));
        }
        // Evict by ownership transfer, without an intermediate allocation or
        // dropping an entry's observation guards under the state mutex.
        loop {
            let evicted = {
                let mut state = self.state();
                let mut evicted = None;
                while state.history.len() > self.limits.max_history {
                    if let Some(old) = state.history.pop_front() {
                        evicted = state.instances.remove(&old);
                        if evicted.is_some() {
                            break;
                        }
                    }
                }
                evicted
            };
            if evicted.is_none() {
                break;
            }
            drop(evicted);
        }
    }
}

impl State {
    pub(super) fn next(&mut self) -> Result<u64> {
        self.serial = self
            .serial
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("identity space".into()))?;
        Ok(self.serial)
    }

    pub(super) fn consumers(&self, provider: InstanceId) -> Vec<InstanceId> {
        self.instances
            .iter()
            .filter_map(|(id, entry)| {
                (entry.phase != Phase::Ended
                    && entry
                        .bindings
                        .values()
                        .flatten()
                        .any(|t| t.instance == provider))
                .then_some(*id)
            })
            .collect()
    }
}
