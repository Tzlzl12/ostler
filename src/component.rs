//! Component Model adapter. Only this module knows Wasmtime's generated ABI.

use std::sync::{Arc, Weak};

use wasmtime::{
    Engine, Store, StoreLimits, StoreLimitsBuilder, Trap,
    component::{Component, HasSelf, Linker, Resource, ResourceTable},
};

use crate::{
    Error, FaultKind, InstanceId, Result,
    kernel::{CallContext, InvocationScope, Shared, Target},
    manifest::MAX_NAME_BYTES,
    observation::StageGuard,
};

wasmtime::component::bindgen!({
    path: "wit",
    world: "plugin",
    imports: { default: async | trappable },
    exports: { default: async },
    with: { "kernel:plugin/host.capability": CapabilityLease },
});

use self::kernel::plugin::host::{CallError, Host, HostCapability};

// Public only inside this private adapter module, as required by bindgen's re-export.
pub struct CapabilityLease {
    alias: String,
    target: Target,
}

struct HostState {
    shared: Weak<Shared>,
    owner: InstanceId,
    context: CallContext,
    scope: InvocationScope,
    table: ResourceTable,
    handles: usize,
    limits: StoreLimits,
}

pub(crate) struct Guest {
    store: Store<HostState>,
    bindings: Plugin,
}

pub(crate) enum Invocation {
    Init,
    Call {
        capability: String,
        method: String,
        payload: Vec<u8>,
    },
    Stop,
}

impl Guest {
    fn linker(engine: &Engine) -> Result<Linker<HostState>> {
        let mut linker = Linker::new(engine);
        Plugin::add_to_linker::<_, HasSelf<_>>(&mut linker, |state| state)
            .map_err(|e| Error::Runtime(e.to_string()))?;
        Ok(linker)
    }

    pub(crate) fn validate(engine: &Engine, component: &Component) -> Result<()> {
        let pre = Self::linker(engine)?
            .instantiate_pre(component)
            .map_err(|e| Error::ComponentAbiMismatch(e.to_string()))?;
        PluginPre::new(pre).map_err(|e| Error::ComponentAbiMismatch(e.to_string()))?;
        Ok(())
    }

    pub(crate) async fn instantiate(
        shared: Arc<Shared>, owner: InstanceId, component: &Component, context: CallContext,
    ) -> Result<Self> {
        let mut table = ResourceTable::new();
        table.set_max_capacity(shared.limits.max_resource_handles);
        let limits = StoreLimitsBuilder::new()
            .memory_size(shared.limits.memory_bytes)
            .table_elements(4096)
            .instances(64)
            .tables(16)
            .memories(16)
            .trap_on_grow_failure(true)
            .build();
        let data = HostState {
            shared: Arc::downgrade(&shared),
            owner,
            context,
            scope: InvocationScope::Init,
            table,
            handles: 0,
            limits,
        };
        let mut store = Store::new(&shared.engine, data);
        store.limiter(|state| &mut state.limits);
        store
            .set_fuel(shared.limits.fuel)
            .map_err(|e| Error::Runtime(e.to_string()))?;
        store
            .fuel_async_yield_interval(Some(shared.limits.fuel_yield_interval))
            .map_err(|e| Error::Runtime(e.to_string()))?;
        let linker = Self::linker(&shared.engine)?;
        let bindings = Plugin::instantiate_async(&mut store, component, &linker)
            .await
            .map_err(|e| runtime_fault(owner, e))?;
        Ok(Self { store, bindings })
    }

    pub(crate) async fn invoke(
        &mut self, context: CallContext, invocation: Invocation,
    ) -> Result<Vec<u8>> {
        let shared = self.store.data().shared.upgrade().ok_or(Error::Revoked)?;
        let owner = self.store.data().owner;
        self.store
            .set_fuel(shared.limits.fuel)
            .map_err(|e| Error::Runtime(e.to_string()))?;
        self.store.data_mut().context = context;
        self.store.data_mut().scope = match &invocation {
            Invocation::Init => InvocationScope::Init,
            Invocation::Call {
                capability, method, ..
            } => InvocationScope::Call {
                capability: capability.clone(),
                method: method.clone(),
            },
            Invocation::Stop => InvocationScope::Stop,
        };
        let guest = self.bindings.kernel_plugin_guest();
        let result = match invocation {
            Invocation::Init => guest
                .call_init(&mut self.store)
                .await
                .map(|result| result.map(|_| Vec::new())),
            Invocation::Call {
                capability,
                method,
                payload,
            } => {
                guest
                    .call_call(&mut self.store, &capability, &method, &payload)
                    .await
            }
            Invocation::Stop => guest
                .call_stop(&mut self.store)
                .await
                .map(|result| result.map(|_| Vec::new())),
        };
        let result = result.map_err(|e| runtime_fault(owner, e))?;
        self.store.data().context.check_deadline()?;
        match &result {
            Ok(bytes) | Err(CallError::Application(bytes)) => {
                shared.check_size(bytes.len(), shared.limits.max_payload_bytes)?;
            }
            Err(CallError::Fault(message) | CallError::NotBound(message)) => {
                shared.check_size(message.len(), shared.limits.max_payload_bytes)?;
            }
            Err(_) => {}
        }
        result.map_err(from_wire)
    }
}

impl Host for HostState {
    async fn resolve(
        &mut self, alias: String,
    ) -> wasmtime::Result<std::result::Result<Option<Resource<CapabilityLease>>, CallError>> {
        let result = (|| {
            let shared = self.shared.upgrade().ok_or(Error::Revoked)?;
            shared.check_size(alias.len(), MAX_NAME_BYTES)?;
            self.context.check_deadline()?;
            let Some(target) = shared.resolve(self.owner, &self.scope, &alias)? else {
                return Ok(None);
            };
            let resource = self
                .table
                .push(CapabilityLease { alias, target })
                .map_err(|_| Error::ResourceLimit("capability handles".into()))?;
            self.handles += 1;
            shared.handles(self.owner, self.handles);
            Ok(Some(resource))
        })();
        Ok(result.map_err(to_wire))
    }
}

impl HostCapability for HostState {
    async fn call(
        &mut self, resource: Resource<CapabilityLease>, method: String, payload: Vec<u8>,
    ) -> wasmtime::Result<std::result::Result<Vec<u8>, CallError>> {
        // Capture at the host-call boundary, before resolving the lease, so
        // denied/revoked calls still terminate a child of this guest invocation.
        let nested = StageGuard::trace("nested_call");
        let stage = &nested;
        let result = nested
            .instrument(async move {
                let lease = self.table.get(&resource).map_err(|_| Error::Revoked)?;
                let alias = lease.alias.clone();
                let expected = lease.target.clone();
                stage.call(
                    expected.instance,
                    &expected.capability,
                    &method,
                    self.context.chain.len(),
                    payload.len(),
                );
                let shared = self.shared.upgrade().ok_or(Error::Revoked)?;
                let resolved = shared.resolve(self.owner, &self.scope, &alias)?;
                if resolved.as_ref() != Some(&expected) {
                    return Err(Error::Revoked);
                }
                shared
                    .invoke(expected, self.context.clone(), method, payload)
                    .await
            })
            .await;
        nested.finish_runtime(&result);
        Ok(result.map_err(to_wire))
    }

    async fn drop(&mut self, resource: Resource<CapabilityLease>) -> wasmtime::Result<()> {
        self.table.delete(resource)?;
        self.handles -= 1;
        if let Some(shared) = self.shared.upgrade() {
            shared.handles(self.owner, self.handles);
        }
        Ok(())
    }
}

fn runtime_fault(instance: InstanceId, error: wasmtime::Error) -> Error {
    let kind = if error.downcast_ref::<Trap>() == Some(&Trap::OutOfFuel) {
        FaultKind::ExecutionBudget
    } else {
        FaultKind::Trap
    };
    let mut message = error.to_string();
    // Never retain arbitrarily large runtime/guest diagnostics in instance history.
    let mut boundary = message.len().min(1024);
    while !message.is_char_boundary(boundary) {
        boundary -= 1;
    }
    message.truncate(boundary);
    Error::Fault {
        instance,
        kind,
        message,
    }
}

fn from_wire(error: CallError) -> Error {
    match error {
        CallError::NotBound(alias) => Error::NotBound(alias),
        CallError::Revoked => Error::Revoked,
        CallError::Busy => Error::Busy,
        CallError::Reentrant => Error::Reentrant,
        CallError::PayloadTooLarge => Error::RemotePayloadTooLarge,
        CallError::ResourceLimit => Error::ResourceLimit("guest capability resources".into()),
        CallError::Application(bytes) => Error::Application(bytes),
        CallError::Fault(message) => Error::Runtime(message),
    }
}

fn to_wire(error: Error) -> CallError {
    match error {
        Error::NotBound(alias) => CallError::NotBound(alias),
        Error::Revoked | Error::NotReady => CallError::Revoked,
        Error::Busy => CallError::Busy,
        Error::Reentrant => CallError::Reentrant,
        Error::PayloadTooLarge { .. } | Error::RemotePayloadTooLarge => CallError::PayloadTooLarge,
        Error::ResourceLimit(_) => CallError::ResourceLimit,
        Error::Application(bytes) => CallError::Application(bytes),
        other => CallError::Fault(other.to_string()),
    }
}
