//! Authoritative instance state, call admission, and host-owned work.

use std::{
    collections::{BTreeMap, VecDeque},
    ops::{Deref, DerefMut},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::{Duration, Instant},
};

use async_lock::{Mutex as AsyncMutex, MutexGuard as AsyncMutexGuard};
use event_listener::Event;
use futures::{
    future::{BoxFuture, FutureExt, poll_fn},
    stream::{FuturesUnordered, Stream},
};
use futures_lite::future::yield_now;
use wasmtime::{Config, Engine, component::Component};

use crate::{
    Error, InstanceSpec, Manifest, Operation, Result,
    operation::Completion,
    runtime::{Guest, Invocation},
};

mod builder;
mod config;
mod lifecycle;
mod management;
pub(crate) mod package;
mod policy;
pub(crate) mod profiler;

use profiler::ProfileContext;
pub use profiler::{
    ProfileBinding, ProfileOptions, ProfileOutcome, ProfilePhase, ProfileProvider, ProfileRecord,
    ProfileSnapshot, Profiler,
};

pub use builder::KernelBuilder;
pub use config::{LimitAllowance, LimitOverrides, RuntimeConfig, RuntimeInstance};
pub use management::{
    EnabledPlugins, InstanceStopResult, ManagementError, PackageLoadFailure, PackageLoadReport,
    StopReport,
};
pub use package::{PackageId, PackageInfo, read_package_manifest};
pub use policy::BehaviorPolicy;

#[cfg(test)]
mod tests;

static NEXT_KERNEL: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ArtifactId {
    kernel: u64,
    serial: u64,
}

/// An incarnation, not a reusable instance name. IDs are scoped to a kernel.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct InstanceId {
    kernel: u64,
    serial: u64,
}

#[derive(Clone, Debug)]
pub struct CapabilityHandle {
    kernel: u64,
    target: Target,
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

/// Per-kernel limits. Store resource handles are bounded independently per instance.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Limits {
    pub max_artifacts: usize,
    pub max_instances: usize,
    /// Ended diagnostics retained in addition to active instances.
    pub max_history: usize,
    pub max_component_bytes: usize,
    pub max_payload_bytes: usize,
    pub max_method_bytes: usize,
    pub max_resource_handles: usize,
    /// Bytes per linear memory, not total Store memory. The adapter allows up to 16 memories.
    pub memory_bytes: usize,
    pub fuel: u64,
    pub fuel_yield_interval: u64,
    pub max_nesting: usize,
    /// Total delegated attempts per root or lifecycle scope, including Busy retries.
    pub max_nested_calls: usize,
    /// Waiting roots per instance; the currently executing root is not counted.
    pub queue_capacity: usize,
    /// Soft boundary deadline from submission, not a wall-clock preemption guarantee.
    pub call_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_artifacts: 64,
            max_instances: 64,
            max_history: 128,
            max_component_bytes: 4 * 1024 * 1024,
            max_payload_bytes: 64 * 1024,
            max_method_bytes: 128,
            max_resource_handles: 64,
            memory_bytes: 8 * 1024 * 1024,
            fuel: 1_000_000,
            fuel_yield_interval: 1_000,
            max_nesting: 32,
            max_nested_calls: 128,
            queue_capacity: 32,
            call_timeout: Duration::from_secs(5),
        }
    }
}

impl Limits {
    pub(crate) fn validate(&self) -> Result<()> {
        for (field, value) in [
            ("max_artifacts", self.max_artifacts),
            ("max_instances", self.max_instances),
            ("queue_capacity", self.queue_capacity),
            ("max_resource_handles", self.max_resource_handles),
            ("memory_bytes", self.memory_bytes),
            ("max_component_bytes", self.max_component_bytes),
            ("max_payload_bytes", self.max_payload_bytes),
            ("max_method_bytes", self.max_method_bytes),
            ("max_nesting", self.max_nesting),
        ] {
            if value == 0 {
                return Err(Error::InvalidLimits(format!("{field} must be positive")));
            }
        }
        if self.fuel == 0 {
            return Err(Error::InvalidLimits("fuel must be positive".into()));
        }
        if self.fuel_yield_interval == 0 || self.fuel_yield_interval > self.fuel {
            return Err(Error::InvalidLimits(
                "fuel_yield_interval must be within 1..=fuel".into(),
            ));
        }
        Ok(())
    }
}

/// The application owns this driver. Activate, submit, and stop enqueue owned work;
/// only `poll`/`drive` execute it. Install performs synchronous validation/compilation.
/// A mutable driver borrow excludes concurrent pumps; use `poll` in an application's
/// event loop to interleave commands rather than blocking on an undriven operation.
pub struct Kernel {
    shared: Arc<Shared>,
    work: FuturesUnordered<BoxFuture<'static, ()>>,
}

impl std::fmt::Debug for Kernel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.shared.state();
        f.debug_struct("Kernel")
            .field("artifacts", &state.artifacts.len())
            .field("instance_records", &state.instances.len())
            .field("owned_work", &self.work.len())
            .finish_non_exhaustive()
    }
}

pub(crate) struct Shared {
    pub(crate) engine: Engine,
    pub(crate) limits: Limits,
    policy: Mutex<BehaviorPolicy>,
    allowance: Option<LimitAllowance>,
    pub(crate) profile: ProfileContext,
    state: Mutex<State>,
    lifecycle: AsyncMutex<()>,
    changed: Arc<Event>,
}

struct State {
    kernel: u64,
    serial: u64,
    artifacts: BTreeMap<ArtifactId, Artifact>,
    instances: BTreeMap<InstanceId, Entry>,
    history: VecDeque<InstanceId>,
}

#[derive(Clone)]
struct Artifact {
    manifest: Manifest,
    component: Component,
    // Only explicit directory registration occupies a package identity.
    directory: Option<PathBuf>,
}

type Slot = Arc<GuestSlot>;

/// Couples exclusive guest ownership to progress notification, not admission.
/// Notify only after unlocking: an awakened waiter must be able to retry.
struct GuestSlot {
    guest: AsyncMutex<Option<Guest>>,
    changed: Arc<Event>,
}

struct GuestGuard<'a> {
    guard: Option<AsyncMutexGuard<'a, Option<Guest>>>,
    changed: &'a Event,
}

impl GuestSlot {
    fn new(changed: Arc<Event>) -> Self {
        Self {
            guest: AsyncMutex::new(None),
            changed,
        }
    }

    async fn lock(&self) -> GuestGuard<'_> {
        GuestGuard {
            guard: Some(self.guest.lock().await),
            changed: &self.changed,
        }
    }

    fn try_lock(&self) -> Option<GuestGuard<'_>> {
        self.guest.try_lock().map(|guard| GuestGuard {
            guard: Some(guard),
            changed: &self.changed,
        })
    }

    fn is_idle(&self) -> bool {
        // A read-only drain probe must not notify its own progress listener.
        self.guest.try_lock().is_some()
    }
}

impl Deref for GuestGuard<'_> {
    type Target = Option<Guest>;

    fn deref(&self) -> &Self::Target {
        self.guard.as_deref().expect("live guest guard")
    }
}

impl DerefMut for GuestGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.guard.as_deref_mut().expect("live guest guard")
    }
}

impl Drop for GuestGuard<'_> {
    fn drop(&mut self) {
        drop(self.guard.take());
        self.changed.notify(usize::MAX);
    }
}

struct Entry {
    name: String,
    manifest: Manifest,
    slot: Slot,
    bindings: BTreeMap<String, Option<Target>>,
    phase: Phase,
    batch: u64,
    reservation: Option<u64>,
    in_flight: bool,
    handles: usize,
    termination: Option<Termination>,
    last_error: Option<Error>,
    queue: VecDeque<Request>,
    worker: bool,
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
    pub(crate) batch: Option<u64>,
    pub(crate) teardown: Option<u64>,
    pub(crate) deadline: Option<Instant>,
    budget: Arc<AtomicUsize>,
}

impl CallContext {
    pub(crate) fn new(limits: &Limits) -> Self {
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

struct Request {
    target: Target,
    method: String,
    payload: Vec<u8>,
    completion: Completion<Vec<u8>>,
    deadline: Instant,
}

impl Kernel {
    /// A low-level host explicitly controls each operation, preserving its authority.
    pub fn new(limits: Limits) -> Result<Self> {
        Self::construct(
            limits,
            BehaviorPolicy::unrestricted(),
            None,
            ProfileContext::default(),
        )
    }

    /// Restrict this Kernel's directory loading, assembly and dependency reuse.
    pub fn with_policy(limits: Limits, policy: BehaviorPolicy) -> Result<Self> {
        Self::construct(limits, policy, None, ProfileContext::default())
    }

    /// Prepare configuration-driven work with explicit program-side grants.
    pub fn builder() -> KernelBuilder {
        KernelBuilder::default()
    }

    fn construct(
        limits: Limits, policy: BehaviorPolicy, allowance: Option<LimitAllowance>,
        profile: ProfileContext,
    ) -> Result<Self> {
        let guard = profile.begin(ProfilePhase::Construct);
        let context = guard.context();
        let result = (|| {
            limits.validate()?;
            let policy = policy.freeze()?;
            let mut config = Config::new();
            config.wasm_component_model(true).consume_fuel(true);
            let engine = context.measure(ProfilePhase::EngineCreate, || {
                Engine::new(&config).map_err(|e| Error::Runtime(e.to_string()))
            })?;
            let kernel = NEXT_KERNEL.fetch_add(1, Ordering::Relaxed);
            let shared = Shared {
                engine,
                limits,
                policy: Mutex::new(policy),
                allowance,
                profile: profile.with_kernel(kernel).detached(),
                lifecycle: AsyncMutex::new(()),
                changed: Arc::new(Event::new()),
                state: Mutex::new(State {
                    kernel,
                    serial: 0,
                    artifacts: BTreeMap::new(),
                    instances: BTreeMap::new(),
                    history: VecDeque::new(),
                }),
            };
            Ok(Self {
                shared: Arc::new(shared),
                work: FuturesUnordered::new(),
            })
        })();
        guard.finish_result(&result);
        result
    }

    /// Effective execution values, not an override permission table.
    pub fn limits(&self) -> &Limits {
        &self.shared.limits
    }

    pub(crate) fn profile_context(&self) -> &ProfileContext {
        &self.shared.profile
    }

    /// Authorize this running incarnation for subsequent reuse requests.
    /// This host-only grant does not add it to a request or authorize another
    /// incarnation with the same name. Ended or foreign IDs cannot be granted.
    pub fn grant_existing(&mut self, instance: InstanceId) -> Result<()> {
        let live = {
            let state = self.shared.state();
            let entry = state
                .instances
                .get(&instance)
                .ok_or(Error::UnknownInstance)?;
            if entry.phase != Phase::Running {
                return Err(Error::NotReady);
            }
            state
                .instances
                .iter()
                .filter(|(_, entry)| entry.phase == Phase::Running)
                .map(|(&id, _)| id)
                .collect()
        };
        self.shared.policy().grant_existing(instance, &live);
        Ok(())
    }

    pub(crate) fn authorize_existing(&self, instance: InstanceId) -> Result<()> {
        self.shared.policy().check_existing(instance)
    }

    pub(crate) fn authorize_dependency_start(&self, name: &str) -> Result<()> {
        self.shared.policy().check_dependency_start(name)
    }

    fn authorize_package_directory(
        &self, directory: &std::path::Path,
    ) -> std::result::Result<PathBuf, ManagementError> {
        let absolute = std::path::absolute(directory).map_err(|source| ManagementError::Io {
            path: directory.to_owned(),
            source,
        })?;
        self.shared.policy().check_package(&absolute)?;
        Ok(absolute)
    }

    /// Validate and compile bytes, without executing the component. This is a
    /// synchronous admission boundary; compilation is not covered by guest fuel.
    pub fn install(&mut self, manifest: Manifest, bytes: &[u8]) -> Result<ArtifactId> {
        self.install_with_directory(manifest, bytes, None, &self.shared.profile.clone())
    }

    fn install_with_directory(
        &mut self, manifest: Manifest, bytes: &[u8], directory: Option<PathBuf>,
        profile: &ProfileContext,
    ) -> Result<ArtifactId> {
        let guard = profile.begin(ProfilePhase::Install);
        guard.name(&manifest.id);
        let context = guard.context();
        let result = (|| {
            context.measure(ProfilePhase::ManifestValidate, || manifest.validate())?;
            self.shared
                .check_size(bytes.len(), self.shared.limits.max_component_bytes)?;
            if self.shared.state().artifacts.len() >= self.shared.limits.max_artifacts {
                return Err(Error::ResourceLimit("artifacts".into()));
            }
            let component = context.measure(ProfilePhase::Compile, || {
                Component::new(&self.shared.engine, bytes).map_err(|e| Error::Abi(e.to_string()))
            })?;
            context.measure(ProfilePhase::AbiValidate, || {
                Guest::validate(&self.shared.engine, &component)
            })?;
            let mut state = self.shared.state();
            let id = ArtifactId {
                kernel: state.kernel,
                serial: state.next()?,
            };
            state.artifacts.insert(
                id,
                Artifact {
                    manifest,
                    component,
                    directory,
                },
            );
            Ok(id)
        })();
        if let Ok(id) = &result {
            guard.artifact(*id);
        }
        guard.finish_result(&result);
        result
    }

    /// Inspect the authoritative declaration without running or changing a component.
    pub fn artifact_manifest(&self, artifact: ArtifactId) -> Result<Manifest> {
        self.shared
            .state()
            .artifacts
            .get(&artifact)
            .map(|artifact| artifact.manifest.clone())
            .ok_or(Error::UnknownArtifact)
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

    pub(crate) fn validate_activation(&self, specs: &[InstanceSpec]) -> Result<Vec<usize>> {
        let state = self.shared.state();
        Ok(lifecycle::validate(&state, &self.shared.limits, specs)?.order)
    }

    /// Publish a batch only after every new instance has initialized. Errors
    /// occurring after admission are reported by the returned operation.
    pub fn activate(&mut self, specs: Vec<InstanceSpec>) -> Result<Operation<Vec<InstanceId>>> {
        if specs.is_empty() {
            self.shared
                .profile
                .begin(ProfilePhase::Activate)
                .finish(ProfileOutcome::Failed);
            return Err(Error::InvalidManifest("empty activation plan".into()));
        }
        self.enqueue_activation(specs, |ids| ids, &self.shared.profile.clone())
    }

    fn enqueue_activation<T: Send + 'static>(
        &mut self, specs: Vec<InstanceSpec>,
        publish: impl FnOnce(Vec<InstanceId>) -> T + Send + 'static, profile: &ProfileContext,
    ) -> Result<Operation<T>> {
        let total = profile.clone().deferred().begin(ProfilePhase::Activate);
        let context = total.context();
        for spec in &specs {
            for target in spec.bindings.values() {
                if let crate::BindingTarget::Existing(id) = target
                    && let Err(error) = self.authorize_existing(*id)
                {
                    total.finish(ProfileOutcome::Failed);
                    return Err(error);
                }
            }
        }
        let (operation, mut completion) = Completion::pair(self.shared.changed.clone());
        if specs.is_empty() {
            completion.finish(Ok(publish(Vec::new())));
            total.finish(ProfileOutcome::Success);
            return Ok(operation);
        }
        let queue = context.begin(ProfilePhase::QueueWait);
        let shared = self.shared.clone();
        self.work.push(
            async move {
                if !completion.start() {
                    queue.finish(ProfileOutcome::Cancelled);
                    total.finish(ProfileOutcome::Cancelled);
                    completion.finish(Err(Error::Cancelled));
                    return;
                }
                queue.finish(ProfileOutcome::Success);
                let result = lifecycle::activate(shared, specs, context)
                    .await
                    .map(publish);
                total.finish_result(&result);
                completion.finish(result);
            }
            .boxed(),
        );
        Ok(operation)
    }

    pub fn capability(&self, instance: InstanceId, name: &str) -> Result<CapabilityHandle> {
        let state = self.shared.state();
        let entry = state.instances.get(&instance).ok_or(Error::Revoked)?;
        if entry.phase != Phase::Running {
            return Err(Error::NotReady);
        }
        if !entry.manifest.provides.contains_key(name) {
            return Err(Error::NotBound(name.into()));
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
        prune_cancelled(&mut entry.queue);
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
        });
        if !entry.worker {
            entry.worker = true;
            let shared = self.shared.clone();
            let id = handle.target.instance;
            self.work
                .push(async move { shared.run_queue(id).await }.boxed());
        }
        Ok(operation)
    }

    /// Refuse implicit cascading. An ended instance is an idempotent stop.
    pub fn stop(&mut self, instance: InstanceId) -> Result<Operation<()>> {
        let total = self.shared.profile.begin(ProfilePhase::Stop);
        total.instance(instance, "");
        let admitted = (|| {
            let state = self.shared.state();
            if !state.instances.contains_key(&instance) {
                return Err(Error::UnknownInstance);
            }
            let consumers = state.consumers(instance);
            if !consumers.is_empty() && state.instances[&instance].phase != Phase::Ended {
                return Err(Error::HasConsumers(consumers));
            }
            Ok(())
        })();
        if let Err(error) = admitted {
            total.finish(ProfileOutcome::Failed);
            return Err(error);
        }
        let (operation, mut completion) = Completion::pair(self.shared.changed.clone());
        let shared = self.shared.clone();
        self.work.push(
            async move {
                if !completion.start() {
                    total.finish(ProfileOutcome::Cancelled);
                    completion.finish(Err(Error::Cancelled));
                    return;
                }
                let result = lifecycle::stop(shared, instance).await;
                total.finish_result(&result);
                completion.finish(result);
            }
            .boxed(),
        );
        Ok(operation)
    }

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

    /// Poll owned work with a bounded completion budget. Pending does not mean
    /// failure: Wasmtime fuel yields and other instance work must keep advancing.
    pub fn poll(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        for _ in 0..32 {
            match std::pin::Pin::new(&mut self.work).poll_next(cx) {
                Poll::Ready(Some(())) => continue,
                Poll::Ready(None) => return Poll::Ready(()),
                Poll::Pending => return Poll::Pending,
            }
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    }

    /// Drive until all currently admitted work finishes. The application must
    /// not block this same thread waiting on an Operation instead of driving.
    pub async fn drive(&mut self) {
        poll_fn(|cx| self.poll(cx)).await
    }
}

impl Shared {
    fn policy(&self) -> MutexGuard<'_, BehaviorPolicy> {
        self.policy
            .lock()
            .expect("kernel policy poisoned by a host panic")
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .expect("kernel state poisoned by a host panic")
    }

    pub(crate) fn check_size(&self, actual: usize, limit: usize) -> Result<()> {
        if actual > limit {
            Err(Error::PayloadTooLarge { limit, actual })
        } else {
            Ok(())
        }
    }

    fn check_request(&self, method: &str, payload: &[u8]) -> Result<()> {
        self.check_size(method.len(), self.limits.max_method_bytes)?;
        self.check_size(payload.len(), self.limits.max_payload_bytes)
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

    pub(crate) fn handles(&self, id: InstanceId, count: usize) {
        if let Some(entry) = self.state().instances.get_mut(&id) {
            entry.handles = count;
        }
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
            self.run_guest(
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

    async fn run_guest(
        self: &Arc<Self>, id: InstanceId, slot: &mut Option<Guest>, context: CallContext,
        invocation: Invocation,
    ) -> Result<Vec<u8>> {
        let guest = slot.as_mut().ok_or(Error::Revoked)?;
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
        let result = guest.invoke(context, invocation).await;
        if let Some(entry) = self.state().instances.get_mut(&id) {
            entry.in_flight = false;
        }
        if matches!(result, Err(Error::Fault { .. })) {
            *slot = None;
            self.end(id, result.as_ref().err().cloned());
        }
        result
    }

    async fn run_queue(self: Arc<Self>, id: InstanceId) {
        loop {
            // Notifications are not state: subscribe before checking either barrier.
            let changed = self.changed.listen();
            let slot = {
                let mut state = self.state();
                let Some(entry) = state.instances.get_mut(&id) else {
                    return;
                };
                prune_cancelled(&mut entry.queue);
                if entry.phase != Phase::Running {
                    for mut request in entry.queue.drain(..) {
                        request.completion.finish(Err(Error::Revoked));
                    }
                }
                if entry.queue.is_empty() {
                    entry.worker = false;
                    return;
                }
                entry.slot.clone()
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
                request.completion.finish(Err(Error::DeadlineExceeded));
                continue;
            }
            if !request.completion.start() {
                request.completion.finish(Err(Error::Cancelled));
                continue;
            }
            let context = CallContext {
                chain: vec![id],
                deadline: Some(request.deadline),
                ..CallContext::new(&self.limits)
            };
            let result = self
                .run_guest(
                    id,
                    &mut guard,
                    context,
                    Invocation::Call {
                        capability: request.target.capability,
                        method: request.method,
                        payload: request.payload,
                    },
                )
                .await;
            request.completion.finish(result);
            drop(guard);
            yield_now().await;
        }
    }

    async fn wait_idle(&self, slots: &[Slot]) {
        loop {
            let changed = self.changed.listen();
            if slots.iter().all(|slot| slot.is_idle()) {
                return;
            }
            changed.await;
        }
    }

    fn end(&self, id: InstanceId, error: Option<Error>) {
        let mut state = self.state();
        if let Some(entry) = state.instances.get_mut(&id) {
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
            for mut request in entry.queue.drain(..) {
                request.completion.finish(Err(Error::Revoked));
            }
            state.history.push_back(id);
        }
        while state.history.len() > self.limits.max_history {
            if let Some(old) = state.history.pop_front() {
                state.instances.remove(&old);
            }
        }
    }
}

impl State {
    fn next(&mut self) -> Result<u64> {
        self.serial = self
            .serial
            .checked_add(1)
            .ok_or_else(|| Error::ResourceLimit("identity space".into()))?;
        Ok(self.serial)
    }

    fn consumers(&self, provider: InstanceId) -> Vec<InstanceId> {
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

fn prune_cancelled(queue: &mut VecDeque<Request>) {
    queue.retain_mut(|request| {
        if request.completion.cancelled() {
            request.completion.finish(Err(Error::Cancelled));
            false
        } else {
            true
        }
    });
}
