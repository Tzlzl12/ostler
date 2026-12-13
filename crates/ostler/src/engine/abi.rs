use super::CompileError;
use wasmtime::component::{Component, Type, types::ComponentItem};

wasmtime::component::bindgen!({
    path: "../../wit/astra",
    world: "plugin",
    imports: { default: async | trappable },
    exports: { default: async },
    additional_derives: [PartialEq, Eq],
});

use kernel::plugin::host::{CallError, Host};

use super::backend::{Bridge, Reply};

#[derive(Default)]
pub(super) enum Context {
    #[default]
    Instantiating,
    Idle,
    // Only the Driver creates this bridge, scoped to one owner and execution.
    Invoking(Box<dyn Bridge>),
}

#[derive(Default)]
pub(super) struct HostState {
    pub(super) context: Context,
    pub(super) limits: wasmtime::StoreLimits,
}

#[derive(Debug, thiserror::Error)]
pub(super) enum BridgeError {
    #[error("host import during instantiation")]
    Instantiating,
    #[error("host import outside active execution")]
    Idle,
    #[error("active execution lost its bridge")]
    Disconnected,
}

impl HostState {
    fn bridge(&mut self) -> wasmtime::Result<&mut dyn Bridge> {
        match &mut self.context {
            Context::Instantiating => Err(BridgeError::Instantiating.into()),
            Context::Idle => Err(BridgeError::Idle.into()),
            Context::Invoking(bridge) => Ok(bridge.as_mut()),
        }
    }
}

async fn receive<T>(reply: Reply<T>) -> wasmtime::Result<Result<T, CallError>> {
    reply
        .await
        .map_err(|error| error.context(BridgeError::Disconnected))
}

impl Host for HostState {
    async fn is_bound(&mut self, alias: String) -> wasmtime::Result<Result<bool, CallError>> {
        receive(self.bridge()?.is_bound(alias)).await
    }

    async fn call(
        &mut self, alias: String, method: String, payload: Vec<u8>,
    ) -> wasmtime::Result<Result<Vec<u8>, CallError>> {
        receive(self.bridge()?.call(alias, method, payload)).await
    }
}

const HOST: &str = "kernel:plugin/host@0.2.0";
const GUEST: &str = "kernel:plugin/guest@0.2.0";

// PluginPre can defer checks until instantiation, including record field order.
// Also enforce exact names, parameter labels and complete interface membership:
// structural subtyping and compatible version lookup are not admission rules.
pub(super) fn check(component: &Component) -> Result<(), CompileError> {
    let engine = component.engine();
    let ty = component.component_type();
    let mut imports = ty.imports(engine);
    let Some((HOST, host)) = imports.next() else {
        return Err(CompileError::Abi(HOST));
    };
    if imports.next().is_some() {
        return Err(CompileError::Abi("unexpected import"));
    }
    let guest = ty
        .get_export(engine, GUEST)
        .ok_or(CompileError::Abi(GUEST))?;
    let host_error = interface(
        engine,
        host.ty,
        HOST,
        &[
            ("is-bound", &["alias"]),
            ("call", &["alias", "method", "payload"]),
        ],
    )?;
    let guest_error = interface(
        engine,
        guest.ty,
        GUEST,
        &[
            ("init", &[]),
            ("call", &["capability", "method", "payload"]),
            ("stop", &[]),
        ],
    )?;
    if host_error != guest_error {
        return Err(CompileError::Abi("guest and host call-error differ"));
    }
    Ok(())
}

fn interface(
    engine: &wasmtime::Engine, item: ComponentItem, name: &'static str,
    functions: &[(&str, &[&str])],
) -> Result<Type, CompileError> {
    let mismatch = CompileError::Abi(name);
    let ComponentItem::ComponentInstance(instance) = item else {
        return Err(mismatch);
    };
    let named_type = |label| match instance.get_export(engine, label)?.ty {
        ComponentItem::Type(ty) => Some(ty),
        _ => None,
    };
    let Some(error) = named_type("call-error") else {
        return Err(mismatch);
    };
    check_error(&error)?;
    if name == GUEST {
        let Some(Type::Record(id)) = named_type("capability-id") else {
            return Err(mismatch);
        };
        if !id
            .fields()
            .map(|f| (f.name, f.ty))
            .eq([("name", Type::String), ("version", Type::String)])
        {
            return Err(mismatch);
        }
    }
    let mut count = 0;
    for (label, export) in instance.exports(engine) {
        match export.ty {
            ComponentItem::ComponentFunc(f) => {
                let Some((_, params)) = functions.iter().find(|(n, _)| *n == label) else {
                    return Err(mismatch);
                };
                if f.async_() || f.params().len() != params.len() || f.results().len() != 1 {
                    return Err(mismatch);
                }
                for ((param, ty), expected) in f.params().zip(*params) {
                    let valid = match param {
                        "capability" => Some(ty) == named_type("capability-id"),
                        "payload" => bytes(Some(&ty)),
                        _ => ty == Type::String,
                    };
                    if param != *expected || !valid {
                        return Err(mismatch);
                    }
                }
                let Some(Type::Result(result)) = f.results().next() else {
                    return Err(mismatch);
                };
                let ok = match label {
                    "call" => bytes(result.ok().as_ref()),
                    "is-bound" => result.ok() == Some(Type::Bool),
                    _ => result.ok().is_none(),
                };
                if !ok || result.err().as_ref() != Some(&error) {
                    return Err(mismatch);
                }
                count += 1;
            }
            ComponentItem::Type(Type::Variant(_)) if label == "call-error" => {}
            ComponentItem::Type(Type::Record(_)) if name == GUEST && label == "capability-id" => {}
            _ => return Err(mismatch),
        }
    }
    if count != functions.len() {
        return Err(mismatch);
    }
    Ok(error)
}

fn bytes(ty: Option<&Type>) -> bool {
    matches!(ty, Some(Type::List(list)) if list.ty() == Type::U8)
}

fn check_error(error: &Type) -> Result<(), CompileError> {
    let mismatch = CompileError::Abi("call-error");
    let Type::Variant(variant) = error else {
        return Err(mismatch);
    };
    let mut cases = variant.cases();
    for expected in [
        "unknown-import",
        "not-bound",
        "method-denied",
        "unavailable",
        "deadline-exceeded",
        "budget-exhausted",
        "payload-too-large",
        "provider-fault",
    ] {
        if !matches!(cases.next(), Some(c) if c.name == expected && c.ty.is_none()) {
            return Err(mismatch);
        }
    }
    if !matches!(cases.next(), Some(c) if c.name == "application" && bytes(c.ty.as_ref()))
        || cases.next().is_some()
    {
        return Err(mismatch);
    }
    Ok(())
}
