//! The host-owned driver, construction, and policy entry points.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    task::{Context, Poll},
};

use async_lock::Mutex as AsyncMutex;
use event_listener::Event;
use futures::{
    future::{BoxFuture, poll_fn},
    stream::{FuturesUnordered, Stream},
};
use wasmtime::{Config, Engine};

use crate::{
    BehaviorPolicy, Error, KernelBuilder, LimitAllowance, Limits, Result,
    observation::ObservationContext, profiler::ProfilePhase,
};

mod artifact;
mod calls;
mod host;
mod lifecycle;
mod slot;
mod state;

pub use artifact::{ArtifactCompiler, ArtifactId, CompiledArtifact};
pub use calls::{CapabilityHandle, HostClient};
pub use host::HostProvider;
pub(crate) use calls::{CallContext, InvocationScope, Target};
pub(crate) use state::Shared;
use state::State;
pub use state::{InstanceId, InstanceSnapshot, Phase, Termination};

#[cfg(test)]
mod tests;

static NEXT_KERNEL: AtomicU64 = AtomicU64::new(1);

/// The application owns this driver. Activate, submit, and stop enqueue owned work;
/// only `poll`/`drive` execute it. Install performs synchronous validation/compilation.
/// A mutable driver borrow excludes concurrent pumps; use `poll` in an application's
/// event loop to interleave commands rather than blocking on an undriven operation.
pub struct Kernel {
    pub(crate) shared: Arc<Shared>,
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

impl Kernel {
    /// A low-level host explicitly controls each operation, preserving its authority.
    pub fn new(limits: Limits) -> Result<Self> {
        Self::construct(
            limits,
            BehaviorPolicy::unrestricted(),
            None,
            ObservationContext::default(),
        )
    }

    /// Restrict this Kernel's directory loading, assembly and dependency reuse.
    pub fn with_policy(limits: Limits, policy: BehaviorPolicy) -> Result<Self> {
        Self::construct(limits, policy, None, ObservationContext::default())
    }

    /// Prepare configuration-driven work with explicit program-side grants.
    pub fn builder() -> KernelBuilder {
        KernelBuilder::default()
    }

    pub(crate) fn construct(
        limits: Limits, policy: BehaviorPolicy, allowance: Option<LimitAllowance>,
        profile: ObservationContext,
    ) -> Result<Self> {
        let guard = profile.begin(ProfilePhase::Construct);
        let context = guard.context();
        let result = guard.scope(|| {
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
                profile: profile.recording().with_kernel(kernel).detached(),
                lifecycle: AsyncMutex::new(()),
                changed: Arc::new(Event::new()),
                state: Mutex::new(State {
                    kernel,
                    serial: 0,
                    artifacts: BTreeMap::new(),
                    packages: BTreeMap::new(),
                    instances: BTreeMap::new(),
                    history: VecDeque::new(),
                }),
            };
            Ok(Self {
                shared: Arc::new(shared),
                work: FuturesUnordered::new(),
            })
        });
        guard.finish_result(&result);
        result
    }

    /// Effective execution values, not an override permission table.
    pub fn limits(&self) -> &Limits {
        &self.shared.limits
    }

    pub(crate) fn profile_context(&self) -> ObservationContext {
        ObservationContext::capture(self.shared.profile.clone())
    }

    /// Authorize this running incarnation for subsequent reuse requests.
    /// This host-only grant does not add it to a request or authorize another
    /// incarnation with the same name. Ended or foreign IDs cannot be granted.
    pub fn grant_existing(&mut self, instance: InstanceId) -> Result<()> {
        let state = self.shared.state();
        let entry = state
            .instances
            .get(&instance)
            .ok_or(Error::UnknownInstance)?;
        if entry.phase != Phase::Running {
            return Err(Error::NotReady);
        }
        // Keep state locked through the grant so pruning sees the validated state.
        // When both locks are held, acquire state before policy.
        self.shared.policy().grant_existing(instance, |id| {
            state
                .instances
                .get(id)
                .is_some_and(|entry| entry.phase == Phase::Running)
        });
        Ok(())
    }

    pub(crate) fn authorize_existing(&self, instance: InstanceId) -> Result<()> {
        self.shared.policy().check_existing(instance)
    }

    pub(crate) fn authorize_dependency_start(&self, name: &str) -> Result<()> {
        self.shared.policy().check_dependency_start(name)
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
