//! Registration and synchronous execution of native providers.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

use super::{
    CallContext, Kernel,
    slot::{Backend, ExecutionSlot},
    state::{Entry, InstanceId, InstanceOrigin, Phase, Shared},
};
use crate::{Error, FaultKind, Manifest, Result, component::Invocation, manifest::validate_name};

/// A trusted native provider driven synchronously by the Kernel.
///
/// Keep callbacks short. Deadlines are checked at the call boundary and
/// cannot interrupt a running callback. Callbacks and destructors must not
/// wait for work on this Kernel. Destructors must not panic.
pub trait HostProvider: Send + 'static {
    fn call(
        &mut self, capability: &str, method: &str, payload: &[u8],
    ) -> std::result::Result<Vec<u8>, Vec<u8>>;

    fn stop(&mut self) -> std::result::Result<(), Vec<u8>> {
        Ok(())
    }
}

impl<F> HostProvider for F
where
    F: FnMut(&str, &str, &[u8]) -> std::result::Result<Vec<u8>, Vec<u8>> + Send + 'static,
{
    fn call(
        &mut self, capability: &str, method: &str, payload: &[u8],
    ) -> std::result::Result<Vec<u8>, Vec<u8>> {
        self(capability, method, payload)
    }
}

impl Kernel {
    /// Register a running native provider with a dependency-free manifest.
    /// Assembly and activation apply the usual policy for existing instances.
    pub fn register_host(
        &mut self, name: impl Into<String>, manifest: Manifest, provider: impl HostProvider,
    ) -> Result<InstanceId> {
        let name = name.into();
        validate_name(&name)?;
        manifest.validate()?;
        if !manifest.dependencies.is_empty() {
            return Err(Error::InvalidManifest(
                "host providers cannot declare dependencies".into(),
            ));
        }

        let mut state = self.shared.state();
        let live = state
            .instances
            .values()
            .filter(|entry| entry.phase != Phase::Ended);
        if live.clone().any(|entry| entry.name == name) {
            return Err(Error::DuplicateInstance(name));
        }
        if live.count() >= self.shared.limits.max_instances {
            return Err(Error::ResourceLimit("instances".into()));
        }
        let id = InstanceId {
            kernel: state.kernel,
            serial: state.next()?,
        };
        let slot = Arc::new(ExecutionSlot::new(
            self.shared.changed.clone(),
            Some(Backend::Host(Box::new(provider))),
        ));
        state.instances.insert(
            id,
            Entry {
                name,
                origin: InstanceOrigin::Host,
                manifest,
                slot,
                bindings: Default::default(),
                phase: Phase::Running,
                batch: 0,
                reservation: None,
                in_flight: false,
                handles: 0,
                termination: None,
                last_error: None,
                queue: Default::default(),
                worker: false,
            },
        );
        Ok(id)
    }
}

impl Shared {
    pub(super) fn invoke_host(
        &self, id: InstanceId, provider: &mut dyn HostProvider, context: CallContext,
        invocation: Invocation,
    ) -> Result<Vec<u8>> {
        let result = catch_unwind(AssertUnwindSafe(|| match invocation {
            Invocation::Call {
                capability,
                method,
                payload,
            } => provider.call(&capability, &method, &payload),
            Invocation::Stop => provider.stop().map(|()| Vec::new()),
            Invocation::Init => unreachable!("host providers start in Running"),
        }));
        let result = result.map_err(|panic| {
            let message = panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
                .unwrap_or("host provider panicked");
            Error::execution_fault(id, FaultKind::Trap, message.to_owned())
        })?;
        context.check_deadline()?;
        result.map_err(Error::Application)
    }
}
