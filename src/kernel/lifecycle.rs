//! Plan before execution; publish once; unwind only the newly created batch.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

use super::{Artifact, CallContext, Entry, GuestSlot, Limits, Phase, Shared, State, Target};
use crate::{
    BindingTarget, Error, InstanceId, InstanceSpec, Result,
    manifest::validate_name,
    runtime::{Guest, Invocation},
};

use super::profiler::{ProfileContext, ProfileOutcome, ProfilePhase};

struct Planned {
    id: InstanceId,
    artifact_id: super::ArtifactId,
    name: String,
    artifact: Artifact,
    bindings: BTreeMap<String, Option<Target>>,
}

pub(super) async fn activate(
    shared: Arc<Shared>, specs: Vec<InstanceSpec>, profile: ProfileContext,
) -> Result<Vec<InstanceId>> {
    let waiting = profile.begin(ProfilePhase::LifecycleWait);
    let _lifecycle = shared.lifecycle.lock().await;
    waiting.finish(ProfileOutcome::Success);
    let (batch, plans, result_ids) =
        profile.measure(ProfilePhase::ActivationValidate, || plan(&shared, specs))?;
    let ids: Vec<_> = plans.iter().map(|plan| plan.id).collect();
    for plan in &plans {
        for (alias, target) in &plan.bindings {
            if let Some(target) = target {
                let binding = profile.begin(ProfilePhase::Binding);
                binding.binding(&plan.name, alias, &BindingTarget::Existing(target.instance));
                binding.instance(plan.id, &plan.name);
                binding.artifact(plan.artifact_id);
                binding.finish(ProfileOutcome::Success);
            }
        }
    }
    {
        let mut state = shared.state();
        for plan in &plans {
            state.instances.insert(
                plan.id,
                Entry {
                    name: plan.name.clone(),
                    manifest: plan.artifact.manifest.clone(),
                    slot: Arc::new(GuestSlot::new(shared.changed.clone())),
                    bindings: plan.bindings.clone(),
                    phase: Phase::Initializing,
                    batch,
                    reservation: None,
                    in_flight: false,
                    handles: 0,
                    termination: None,
                    last_error: None,
                    queue: VecDeque::new(),
                    worker: false,
                },
            );
        }
    }
    let context = CallContext {
        batch: Some(batch),
        ..CallContext::new(&shared.limits)
    };
    for plan in &plans {
        let startup = profile.begin(ProfilePhase::InstanceStart);
        startup.instance(plan.id, &plan.name);
        startup.artifact(plan.artifact_id);
        let instance_profile = startup.context();
        let slot = shared.state().instances[&plan.id].slot.clone();
        let mut guard = slot.lock().await;
        let mut init_context = context.clone();
        init_context.chain.push(plan.id);
        let instantiate = instance_profile.begin(ProfilePhase::Instantiate);
        instantiate.instance(plan.id, &plan.name);
        instantiate.artifact(plan.artifact_id);
        let instantiated = Guest::instantiate(
            shared.clone(),
            plan.id,
            &plan.artifact.component,
            init_context.clone(),
        )
        .await;
        instantiate.finish_result(&instantiated);
        let result = match instantiated {
            Ok(guest) => {
                *guard = Some(guest);
                let init = instance_profile.begin(ProfilePhase::Init);
                init.instance(plan.id, &plan.name);
                init.artifact(plan.artifact_id);
                let result = shared
                    .run_guest(plan.id, &mut guard, init_context, Invocation::Init)
                    .await
                    .map(|_| ());
                init.finish_result(&result);
                result
            }
            Err(error) => Err(error),
        };
        drop(guard);
        if let Err(cause) = result {
            if let Some(entry) = shared.state().instances.get_mut(&plan.id) {
                entry.last_error = Some(cause.clone());
            }
            startup.finish(ProfileOutcome::Failed);
            return Err(rollback(&shared, &ids, cause, &profile).await);
        }
        shared
            .state()
            .instances
            .get_mut(&plan.id)
            .expect("activation entry")
            .phase = Phase::Ready;
        let ready = instance_profile.begin(ProfilePhase::Ready);
        ready.instance(plan.id, &plan.name);
        ready.finish(ProfileOutcome::Success);
        startup.finish(ProfileOutcome::Success);
    }
    // Publication is one metadata commit, not an external side-effect transaction.
    let publish = profile.begin(ProfilePhase::Publish);
    let invalid = {
        let mut state = shared.state();
        let invalid = plans.iter().any(|plan| {
            state
                .instances
                .get(&plan.id)
                .is_none_or(|entry| entry.phase != Phase::Ready)
                || plan.bindings.values().flatten().any(|target| {
                    state.instances.get(&target.instance).is_none_or(|entry| {
                        entry.phase != Phase::Running
                            && !(entry.phase == Phase::Ready && entry.batch == batch)
                    })
                })
        });
        if !invalid {
            for id in &ids {
                state
                    .instances
                    .get_mut(id)
                    .expect("ready activation entry")
                    .phase = Phase::Running;
            }
        }
        invalid
    };
    publish.finish(if invalid {
        ProfileOutcome::Failed
    } else {
        ProfileOutcome::Success
    });
    if invalid {
        return Err(rollback(&shared, &ids, Error::Revoked, &profile).await);
    }
    Ok(result_ids)
}

async fn rollback(
    shared: &Arc<Shared>, ids: &[InstanceId], cause: Error, profile: &ProfileContext,
) -> Error {
    let total = profile.begin(ProfilePhase::Rollback);
    let context = total.context();
    let mut cleanup = Vec::new();
    for id in ids.iter().rev() {
        let cleanup_record = context.begin(ProfilePhase::Cleanup);
        cleanup_record.instance(*id, "");
        let result = cleanup_one(shared, *id).await;
        cleanup_record.finish_result(&result);
        if let Err(error) = result {
            cleanup.push(error);
        }
    }
    total.finish(if cleanup.is_empty() {
        ProfileOutcome::Success
    } else {
        ProfileOutcome::Failed
    });
    Error::ActivationFailed {
        cause: Box::new(cause),
        cleanup,
    }
}

pub(super) struct Validated {
    artifacts: Vec<Artifact>,
    pub(super) order: Vec<usize>,
}

/// Shared pure preflight for explicit activation and capability assembly.
pub(super) fn validate(
    state: &State, limits: &Limits, specs: &[InstanceSpec],
) -> Result<Validated> {
    if specs.is_empty() {
        return Err(Error::InvalidManifest("empty activation plan".into()));
    }
    let active = state
        .instances
        .values()
        .filter(|entry| entry.phase != Phase::Ended)
        .count();
    if specs.len() > limits.max_instances.saturating_sub(active) {
        return Err(Error::ResourceLimit("instances".into()));
    }
    let mut names = BTreeMap::new();
    let mut artifacts = Vec::new();
    for (index, spec) in specs.iter().enumerate() {
        validate_name(&spec.name)?;
        if names.insert(spec.name.clone(), index).is_some()
            || state
                .instances
                .values()
                .any(|entry| entry.name == spec.name && entry.phase != Phase::Ended)
        {
            return Err(Error::DuplicateInstance(spec.name.clone()));
        }
        artifacts.push(
            state
                .artifacts
                .get(&spec.artifact)
                .cloned()
                .ok_or(Error::UnknownArtifact)?,
        );
    }
    let mut dependencies = vec![BTreeSet::new(); specs.len()];
    for (index, spec) in specs.iter().enumerate() {
        let manifest = &artifacts[index].manifest;
        for alias in spec.bindings.keys() {
            if !manifest
                .requires
                .iter()
                .any(|dependency| &dependency.alias == alias)
            {
                return Err(Error::NotBound(alias.clone()));
            }
        }
        for dependency in &manifest.requires {
            let Some(binding) = spec.bindings.get(&dependency.alias) else {
                if dependency.optional {
                    continue;
                }
                return Err(Error::MissingDependency {
                    instance: spec.name.clone(),
                    alias: dependency.alias.clone(),
                });
            };
            let provides = match binding {
                BindingTarget::Existing(id) => {
                    let entry = state.instances.get(id).ok_or(Error::Revoked)?;
                    if entry.phase != Phase::Running {
                        return Err(Error::Revoked);
                    }
                    &entry.manifest.provides
                }
                BindingTarget::Batch(name) => {
                    let provider = *names.get(name).ok_or_else(|| Error::MissingDependency {
                        instance: spec.name.clone(),
                        alias: dependency.alias.clone(),
                    })?;
                    dependencies[index].insert(provider);
                    &artifacts[provider].manifest.provides
                }
            };
            if !provides.contains(&dependency.capability) {
                return Err(Error::Incompatible(dependency.capability.name.clone()));
            }
        }
    }
    let mut order = Vec::new();
    let mut remaining: BTreeSet<_> = (0..specs.len()).collect();
    while let Some(index) = remaining.iter().copied().find(|index| {
        dependencies[*index]
            .iter()
            .all(|provider| !remaining.contains(provider))
    }) {
        remaining.remove(&index);
        order.push(index);
    }
    if !remaining.is_empty() {
        return Err(Error::Cycle(
            remaining.iter().map(|i| specs[*i].name.clone()).collect(),
        ));
    }
    Ok(Validated { artifacts, order })
}

fn plan(shared: &Shared, specs: Vec<InstanceSpec>) -> Result<(u64, Vec<Planned>, Vec<InstanceId>)> {
    let mut state = shared.state();
    let validated = validate(&state, &shared.limits, &specs)?;
    let batch = state.next()?;
    let mut ids = Vec::new();
    for _ in &specs {
        ids.push(InstanceId {
            kernel: state.kernel,
            serial: state.next()?,
        });
    }
    let names: BTreeMap<_, _> = specs
        .iter()
        .zip(&ids)
        .map(|(spec, id)| (spec.name.as_str(), *id))
        .collect();
    let plans = validated
        .order
        .into_iter()
        .map(|index| {
            let spec = &specs[index];
            let artifact = &validated.artifacts[index];
            let bindings = artifact
                .manifest
                .requires
                .iter()
                .map(|dependency| {
                    let target = spec.bindings.get(&dependency.alias).map(|binding| Target {
                        instance: match binding {
                            BindingTarget::Existing(id) => *id,
                            BindingTarget::Batch(name) => names[name.as_str()],
                        },
                        capability: dependency.capability.name.clone(),
                    });
                    (dependency.alias.clone(), target)
                })
                .collect();
            Planned {
                id: ids[index],
                name: spec.name.clone(),
                artifact: artifact.clone(),
                artifact_id: spec.artifact,
                bindings,
            }
        })
        .collect();
    Ok((batch, plans, ids))
}

pub(super) async fn stop(shared: Arc<Shared>, id: InstanceId) -> Result<()> {
    let _lifecycle = shared.lifecycle.lock().await;
    {
        let state = shared.state();
        let entry = state.instances.get(&id).ok_or(Error::UnknownInstance)?;
        if entry.phase == Phase::Ended {
            return Ok(());
        }
        let consumers = state.consumers(id);
        if !consumers.is_empty() {
            return Err(Error::HasConsumers(consumers));
        }
    }
    cleanup_one(&shared, id).await
}

async fn cleanup_one(shared: &Arc<Shared>, id: InstanceId) -> Result<()> {
    let (slot, needs_stop) = {
        let mut state = shared.state();
        let Some(entry) = state.instances.get_mut(&id) else {
            return Ok(());
        };
        if entry.phase == Phase::Ended {
            return Ok(());
        }
        let needs_stop = entry.phase != Phase::Initializing
            || entry.slot.try_lock().is_some_and(|slot| slot.is_some());
        entry.phase = Phase::Stopping;
        for mut request in entry.queue.drain(..) {
            request.completion.finish(Err(Error::Revoked));
        }
        (entry.slot.clone(), needs_stop)
    };
    // Reserve the declared dependency closure before holding any execution slot.
    // Roots wait; unrelated nested callers receive Busy. In-flight guest work
    // drains under fuel, then teardown can call its retained dependencies.
    let reservation = Reservation::new(shared, id)?;
    let slots: Vec<_> = {
        let state = shared.state();
        reservation
            .ids
            .iter()
            .filter_map(|id| state.instances.get(id).map(|entry| entry.slot.clone()))
            .collect()
    };
    shared.wait_idle(&slots).await;
    let mut guard = slot.lock().await;
    let result = if needs_stop && guard.is_some() {
        let context = CallContext {
            chain: vec![id],
            teardown: Some(reservation.token),
            ..CallContext::new(&shared.limits)
        };
        shared
            .run_guest(id, &mut guard, context, Invocation::Stop)
            .await
            .map(|_| ())
    } else {
        Ok(())
    };
    // This profile has only Store-owned resources, no detached IO/tasks. Even a
    // business stop error can therefore end with released resources, but must be
    // reported as a faulty termination, not as a successful cleanup.
    *guard = None;
    drop(guard);
    let final_error = result.as_ref().err().cloned().or_else(|| {
        shared
            .state()
            .instances
            .get(&id)
            .and_then(|entry| entry.last_error.clone())
    });
    shared.end(id, final_error);
    result
}

pub(super) struct Reservation {
    shared: Arc<Shared>,
    token: u64,
    ids: BTreeSet<InstanceId>,
}

impl Reservation {
    pub(super) fn new(shared: &Arc<Shared>, root: InstanceId) -> Result<Self> {
        let mut state = shared.state();
        let token = state.next()?;
        let mut ids = BTreeSet::new();
        let mut pending = vec![root];
        while let Some(id) = pending.pop() {
            if !ids.insert(id) {
                continue;
            }
            if let Some(entry) = state.instances.get(&id) {
                pending.extend(
                    entry
                        .bindings
                        .values()
                        .flatten()
                        .map(|target| target.instance),
                );
            }
        }
        for id in &ids {
            if let Some(entry) = state.instances.get_mut(id) {
                entry.reservation = Some(token);
            }
        }
        Ok(Self {
            shared: shared.clone(),
            token,
            ids,
        })
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut state = self.shared.state();
        for id in &self.ids {
            if let Some(entry) = state.instances.get_mut(id)
                && entry.reservation == Some(self.token)
            {
                entry.reservation = None;
            }
        }
        drop(state);
        self.shared.changed.notify(usize::MAX);
    }
}
