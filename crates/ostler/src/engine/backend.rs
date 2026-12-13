//! Exclusive Wasmtime execution. Only a completed, safe call returns its Store.
use super::abi::{BridgeError, Context, exports::kernel::plugin::guest::CapabilityId};
use super::{Component, HostState, Plugin};
use crate::runtime::Limits;
use wasmtime::{Store, StoreLimitsBuilder, Trap};

pub use super::abi::kernel::plugin::host::CallError as GuestError;

pub(crate) type Reply<T> =
    futures::future::BoxFuture<'static, wasmtime::Result<Result<T, GuestError>>>;

pub(crate) trait Bridge: Send {
    fn is_bound(&mut self, alias: String) -> Reply<bool>;
    fn call(&mut self, alias: String, method: String, payload: Vec<u8>) -> Reply<Vec<u8>>;
}

pub(crate) enum Invocation {
    Init,
    Call {
        capability: crate::CapabilityId,
        method: Box<str>,
        payload: Box<[u8]>,
    },
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultKind {
    FuelExhausted,
    WasmTrap,
    AbiFault,
    EngineFailure,
    Configuration,
    InstantiationProtocol,
    InternalFailure,
    NativePanic,
    InterruptedUnsafe,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    pub kind: FaultKind,
    pub message: Box<str>,
    pub truncated: bool,
    /// Bounded secondary diagnostic when both polling and dropping the
    /// borrowing Native future panicked. The primary message remains intact.
    pub future_drop_failure: Option<Box<str>>,
    pub future_drop_truncated: bool,
}

impl Fault {
    fn from_error(error: wasmtime::Error, limit: usize) -> Self {
        let kind = match error.downcast_ref::<BridgeError>() {
            Some(BridgeError::Instantiating) => FaultKind::InstantiationProtocol,
            Some(_) => FaultKind::InternalFailure,
            None => match error.downcast_ref::<Trap>() {
                Some(Trap::OutOfFuel) => FaultKind::FuelExhausted,
                Some(
                    Trap::CannotEnterComponent
                    | Trap::CannotLeaveComponent
                    | Trap::InvalidChar
                    | Trap::StringOutOfBounds
                    | Trap::ListOutOfBounds
                    | Trap::InvalidDiscriminant
                    | Trap::UnalignedPointer,
                ) => FaultKind::AbiFault,
                Some(_) => FaultKind::WasmTrap,
                None => FaultKind::EngineFailure,
            },
        };
        Self::new(kind, error, limit)
    }

    pub(crate) fn new(kind: FaultKind, error: impl std::fmt::Display, limit: usize) -> Self {
        let mut message = error.to_string();
        let truncated = message.len() > limit;
        message.truncate(message.floor_char_boundary(limit));
        Self {
            kind,
            message: message.into_boxed_str(),
            truncated,
            future_drop_failure: None,
            future_drop_truncated: false,
        }
    }
}

pub(crate) struct Backend {
    bindings: Plugin,
    store: Store<HostState>,
    fuel: u64,
    diagnostic_limit: usize,
    // Field drop order keeps the permit until all executable resources are gone.
    _component: Component,
}

impl Backend {
    pub(crate) async fn instantiate(component: Component, limits: &Limits) -> Result<Self, Fault> {
        let wasm = &limits.wasm;
        let diagnostic_limit = limits.max_diagnostic_message_bytes;
        let state = HostState {
            context: Context::Instantiating,
            limits: StoreLimitsBuilder::new()
                .memory_size(wasm.max_memory_bytes_per_memory)
                .memories(wasm.max_memories_per_store)
                .table_elements(wasm.max_table_elements_per_table)
                .tables(wasm.max_tables_per_store)
                .instances(wasm.max_core_instances_per_store)
                .build(),
        };
        let pre = &component.0.bindings;
        let mut store = Store::new(pre.engine(), state);
        store.limiter(|state| &mut state.limits);
        let fuel = wasm.fuel_per_execution;
        store
            .fuel_async_yield_interval(Some(wasm.fuel_yield_interval))
            .and_then(|()| store.set_fuel(fuel))
            .map_err(|e| Fault::new(FaultKind::Configuration, e, diagnostic_limit))?;
        let bindings = pre
            .instantiate_async(&mut store)
            .await
            .map_err(|e| Fault::from_error(e, diagnostic_limit))?;
        store.data_mut().context = Context::Idle;
        Ok(Self {
            bindings,
            store,
            fuel,
            diagnostic_limit,
            _component: component,
        })
    }

    pub(crate) async fn execute(
        mut self, op: Invocation, bridge: Box<dyn Bridge>,
    ) -> Result<(Self, Result<Vec<u8>, GuestError>), Fault> {
        let store = &mut self.store;
        if !matches!(store.data().context, Context::Idle) {
            return Err(Fault::new(
                FaultKind::InternalFailure,
                "backend was not idle",
                self.diagnostic_limit,
            ));
        }
        // The yield interval persists across invocations. Resuming a pending
        // host import never goes through this entry or replenishes fuel.
        store
            .set_fuel(self.fuel)
            .map_err(|e| Fault::new(FaultKind::Configuration, e, self.diagnostic_limit))?;
        store.data_mut().context = Context::Invoking(bridge);
        let guest = self.bindings.kernel_plugin_guest();
        // Wasmtime 50 performs post-return inside the generated async call.
        let outcome = match op {
            Invocation::Init => guest
                .call_init(&mut *store)
                .await
                .map(|r| r.map(|()| Vec::new())),
            Invocation::Call {
                capability,
                method,
                payload,
            } => {
                let id = CapabilityId {
                    name: capability.name().to_owned(),
                    version: capability.version().to_string(),
                };
                guest.call_call(&mut *store, &id, &method, &payload).await
            }
            Invocation::Stop => guest
                .call_stop(&mut *store)
                .await
                .map(|r| r.map(|()| Vec::new())),
        }
        .map_err(|e| Fault::from_error(e, self.diagnostic_limit))?;
        store.data_mut().context = Context::Idle;
        Ok((self, outcome))
    }
}
