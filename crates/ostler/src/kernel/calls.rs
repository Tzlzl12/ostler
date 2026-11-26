//! Capability admission and execution of root and delegated calls.

use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};

use futures::future::{BoxFuture, FutureExt};
use futures_lite::future::yield_now;

use super::{
    Kernel,
    slot::{Backend, Slot},
    state::{InstanceId, Phase, Shared},
};
use crate::{
    Error, Limits, Operation, Result,
    component::Invocation,
    observation::StageGuard,
    operation::Completion,
};

#[derive(Clone, Debug)]
pub struct CapabilityHandle {
    kernel: u64,
    target: Target,
}

/// A host client bound to one instance and an exact capability version.
pub trait HostClient: Sized {
    const CAPABILITY: &'static str;
    const VERSION: &'static str;

    fn bind(kernel: &Kernel, instance: InstanceId) -> Result<Self>;
    fn handle(&self) -> &CapabilityHandle;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Target {
    pub(crate) instance: InstanceId,
    pub(crate) capability: String,
}

/// Identity of the invocation actually entered, never a guest-supplied label.
/// Init and Stop are not inferred from method names.
#[derive(Clone, Debug)]
pub(crate) enum InvocationScope {
    Init,
    Call { capability: String, method: String },
    Stop,
}

#[derive(Clone)]
pub(crate) struct CallContext {
    pub(crate) chain: Vec<InstanceId>,
    pub(super) batch: Option<u64>,
    pub(super) teardown: Option<u64>,
    pub(super) deadline: Option<Instant>,
    pub(super) budget: Arc<AtomicUsize>,
}

impl CallContext {
    pub(super) fn new(limits: &Limits) -> Self {
        Self {
            chain: Vec::new(),
            batch: None,
            teardown: None,
            deadline: None,
            budget: Arc::new(AtomicUsize::new(limits.max_nested_calls)),
        }
    }

    fn charge_nested(&self) -> Result<()> {
        self.budget
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(1)
            })
            .map(|_| ())
            .map_err(|_| Error::ResourceLimit("delegated call budget".into()))
    }

    pub(crate) fn check_deadline(&self) -> Result<()> {
        if self
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            Err(Error::DeadlineExceeded)
        } else {
            Ok(())
        }
    }
}

pub(super) struct Request {
    pub(super) target: Target,
    pub(super) method: String,
    pub(super) payload: Vec<u8>,
    pub(super) completion: Completion<Vec<u8>>,
    pub(super) deadline: Instant,
    pub(super) call: StageGuard,
    pub(super) queue: StageGuard,
}

impl Request {
    pub(super) fn finish(mut self, result: Result<Vec<u8>>) {
        self.queue.finish_runtime(&result);
        self.call.finish_runtime(&result);
        self.completion.finish(result);
    }
}

impl Kernel {
    pub fn capability(&self, instance: InstanceId, name: &str) -> Result<CapabilityHandle> {
        self.bind_capability(instance, name, None)
    }

    /// Bind a running instance's capability to its exact canonical SemVer string.
    /// Version matching includes prerelease and build metadata.
    pub fn capability_exact(
        &self, instance: InstanceId, name: &str, version: &str,
    ) -> Result<CapabilityHandle> {
        self.bind_capability(instance, name, Some(version))
    }

    fn bind_capability(
        &self, instance: InstanceId, name: &str, version: Option<&str>,
    ) -> Result<CapabilityHandle> {
        let state = self.shared.state();
        let entry = state.instances.get(&instance).ok_or(Error::Revoked)?;
        if entry.phase != Phase::Running {
            return Err(Error::NotReady);
        }
        let provided = entry.manifest.provides.get(name).ok_or_else(|| Error::NotBound(name.into()))?;
        if version.is_some_and(|expected| provided.version.to_string() != expected) {
            return Err(Error::Incompatible(name.into()));
        }
        Ok(CapabilityHandle {
            kernel: state.kernel,
            target: Target {
                instance,
                capability: name.into(),
            },
        })
    }

    /// Admit an external root. Waiting roots are FIFO within each instance.
    pub fn submit(
        &mut self, handle: &CapabilityHandle, method: &str, payload: Vec<u8>,
    ) -> Result<Operation<Vec<u8>>> {
        let mut call = Some(StageGuard::trace("call"));
        call.as_ref().expect("call stage").call(
            handle.target.instance,
            &handle.target.capability,
            method,
            0,
            payload.len(),
        );
        let mut queue = Some(
            call.as_ref()
                .expect("call stage")
                .scope(|| StageGuard::trace("call_queue_wait")),
        );
        let mut cancelled = Vec::new();
        let result = (|| {
            self.shared.check_request(method, &payload)?;
            let mut state = self.shared.state();
            if handle.kernel != state.kernel {
                return Err(Error::Revoked);
            }
            let entry = state
                .instances
                .get_mut(&handle.target.instance)
                .ok_or(Error::Revoked)?;
            if entry.phase != Phase::Running {
                return Err(Error::Revoked);
            }
            entry.manifest.command(&handle.target.capability, method)?;
            cancelled = prune_cancelled(&mut entry.queue);
            if entry.queue.len() >= self.shared.limits.queue_capacity {
                return Err(Error::QueueFull);
            }
            let (operation, completion) = Completion::pair(self.shared.changed.clone());
            let deadline = Instant::now()
                .checked_add(self.shared.limits.call_timeout)
                .ok_or_else(|| {
                    Error::InvalidLimits("call deadline is outside the clock range".into())
                })?;
            entry.queue.push_back(Request {
                target: handle.target.clone(),
                method: method.into(),
                payload,
                completion,
                deadline,
                call: call.take().expect("call stage"),
                queue: queue.take().expect("queue stage"),
            });
            if !entry.worker {
                entry.worker = true;
                let shared = self.shared.clone();
                let id = handle.target.instance;
                self.work
                    .push(async move { shared.run_queue(id).await }.boxed());
            }
            Ok(operation)
        })();
        for request in cancelled {
            request.finish(Err(Error::Cancelled));
        }
        if let Some(queue) = queue {
            queue.finish_runtime(&result);
        }
        if let Some(call) = call {
            call.finish_runtime(&result);
        }
        result
    }
}

impl Shared {
    pub(crate) fn check_size(actual: usize, limit: usize) -> Result<()> {
        if actual > limit {
            Err(Error::PayloadTooLarge { limit, actual })
        } else {
            Ok(())
        }
    }

    fn check_request(&self, method: &str, payload: &[u8]) -> Result<()> {
        Self::check_size(method.len(), self.limits.max_method_bytes)?;
        Self::check_size(payload.len(), self.limits.max_payload_bytes)
    }

    /// Call may use only aliases listed by that command. Init and Stop keep the
    /// instance's declared bindings and do not treat a method name as lifecycle.
    pub(crate) fn resolve(
        &self, owner: InstanceId, scope: &InvocationScope, alias: &str,
    ) -> Result<Option<Target>> {
        let state = self.state();
        let entry = state.instances.get(&owner).ok_or(Error::Revoked)?;
        if let InvocationScope::Call { capability, method } = scope {
            let allowed = entry
                .manifest
                .command(capability, method)?
                .dependencies
                .iter()
                .any(|dependency| dependency == alias);
            if !allowed {
                return Err(Error::NotBound(alias.into()));
            }
        }
        entry
            .bindings
            .get(alias)
            .cloned()
            .ok_or_else(|| Error::NotBound(alias.into()))
    }

    fn admission(&self, target: &Target, context: &CallContext) -> Result<Slot> {
        if context.chain.contains(&target.instance) {
            return Err(Error::Reentrant);
        }
        if context.chain.len() >= self.limits.max_nesting {
            return Err(Error::ResourceLimit("call depth".into()));
        }
        let state = self.state();
        let entry = state
            .instances
            .get(&target.instance)
            .ok_or(Error::Revoked)?;
        let teardown = context.teardown.is_some() && context.teardown == entry.reservation;
        let allowed = entry.phase == Phase::Running
            || (entry.phase == Phase::Ready && context.batch == Some(entry.batch))
            || (matches!(entry.phase, Phase::Ready | Phase::Stopping) && teardown);
        if !allowed {
            return Err(Error::Revoked);
        }
        if let Some(reservation) = entry.reservation {
            // A drain barrier closes new ingress, not the dependency calls of
            // guest work that already held a reserved slot when it was installed.
            let continuing = context.chain.iter().any(|caller| {
                state
                    .instances
                    .get(caller)
                    .is_some_and(|entry| entry.reservation == Some(reservation) && entry.in_flight)
            });
            if context.teardown != Some(reservation) && !continuing {
                return Err(Error::Busy);
            }
        }
        Ok(entry.slot.clone())
    }

    pub(crate) fn invoke(
        self: Arc<Self>, target: Target, mut context: CallContext, method: String, payload: Vec<u8>,
    ) -> BoxFuture<'static, Result<Vec<u8>>> {
        async move {
            self.check_request(&method, &payload)?;
            context.check_deadline()?;
            context.charge_nested()?;
            let slot = self.admission(&target, &context)?;
            let mut guard = slot.try_lock().ok_or(Error::Busy)?;
            context.chain.push(target.instance);
            self.run_instance(
                target.instance,
                &mut guard,
                context,
                Invocation::Call {
                    capability: target.capability,
                    method,
                    payload,
                },
            )
            .await
        }
        .boxed()
    }

    pub(super) async fn run_instance(
        self: &Arc<Self>, id: InstanceId, slot: &mut Option<Backend>, context: CallContext,
        invocation: Invocation,
    ) -> Result<Vec<u8>> {
        let backend = slot.as_mut().ok_or(Error::Revoked)?;
        {
            let mut state = self.state();
            let entry = state.instances.get_mut(&id).ok_or(Error::Revoked)?;
            if let Invocation::Call {
                capability, method, ..
            } = &invocation
            {
                entry.manifest.command(capability, method)?;
            }
            entry.in_flight = true;
        }
        let result = match backend {
            Backend::Wasm(guest) => guest.invoke(context, invocation).await,
            Backend::Host(provider) => self.invoke_host(id, provider.as_mut(), context, invocation),
        };
        let result = match &result {
            Ok(bytes) | Err(Error::Application(bytes)) => {
                Self::check_size(bytes.len(), self.limits.max_payload_bytes).and(result)
            }
            _ => result,
        };
        if let Some(entry) = self.state().instances.get_mut(&id) {
            entry.in_flight = false;
        }
        if matches!(result, Err(Error::Fault { .. })) {
            *slot = None;
            self.end(id, result.as_ref().err().cloned());
        }
        result
    }

    pub(super) async fn run_queue(self: Arc<Self>, id: InstanceId) {
        loop {
            // Notifications are not state: subscribe before checking either barrier.
            let changed = self.changed.listen();
            let mut cancelled = Vec::new();
            let mut revoked = VecDeque::new();
            let slot = {
                let mut state = self.state();
                if let Some(entry) = state.instances.get_mut(&id) {
                    cancelled = prune_cancelled(&mut entry.queue);
                    if entry.phase != Phase::Running {
                        revoked = std::mem::take(&mut entry.queue);
                    }
                    if entry.queue.is_empty() {
                        entry.worker = false;
                        None
                    } else {
                        Some(entry.slot.clone())
                    }
                } else {
                    None
                }
            };
            for request in cancelled {
                request.finish(Err(Error::Cancelled));
            }
            for request in revoked {
                request.finish(Err(Error::Revoked));
            }
            let Some(slot) = slot else {
                return;
            };
            // Root waiters own no execution slot while waiting for admission.
            let reserved = self
                .state()
                .instances
                .get(&id)
                .is_none_or(|e| e.reservation.is_some());
            if reserved {
                changed.await;
                continue;
            }
            let Some(mut guard) = slot.try_lock() else {
                changed.await;
                continue;
            };
            drop(changed);
            let request = self
                .state()
                .instances
                .get_mut(&id)
                .and_then(|entry| entry.queue.pop_front());
            let Some(mut request) = request else {
                continue;
            };
            if Instant::now() >= request.deadline {
                request.finish(Err(Error::DeadlineExceeded));
                continue;
            }
            if !request.completion.start() {
                request.finish(Err(Error::Cancelled));
                continue;
            }
            request
                .queue
                .finish(crate::profiler::ProfileOutcome::Success);
            let context = CallContext {
                chain: vec![id],
                deadline: Some(request.deadline),
                ..CallContext::new(&self.limits)
            };
            let result = request
                .call
                .instrument(self.run_instance(
                    id,
                    &mut guard,
                    context,
                    Invocation::Call {
                        capability: request.target.capability,
                        method: request.method,
                        payload: request.payload,
                    },
                ))
                .await;
            request.call.finish_runtime(&result);
            request.completion.finish(result);
            drop(guard);
            yield_now().await;
        }
    }
}

fn prune_cancelled(queue: &mut VecDeque<Request>) -> Vec<Request> {
    // The common path allocates nothing; retired guards are finished only after
    // the caller releases state, since subscriber callbacks may inspect it.
    if queue.iter().all(|request| !request.completion.cancelled()) {
        return Vec::new();
    }
    let mut cancelled = Vec::new();
    for _ in 0..queue.len() {
        let request = queue.pop_front().expect("queued request");
        if request.completion.cancelled() {
            cancelled.push(request);
        } else {
            queue.push_back(request);
        }
    }
    cancelled
}
