//! Enable the `host` feature in the host application. For a capability trait
//! called `Store`, construct `StoreApi::client(&instance)` and await its
//! methods. The constructor checks only the immutable export contract. A
//! client neither keeps the Runtime running nor retries a failed call.
//!
//! Native providers may use `StoreApi::export()` in their descriptor and
//! `StoreApi::dispatch_native(self, &request)` inside HostProvider::call.
//! The provider chooses how to encode a protocol failure as application bytes.
use crate::Codec;
use ostler::CapabilityId;
use ostler::runtime::{CallError, GuestError, ReturnedError};
use std::fmt;

#[doc(hidden)]
pub use ostler::{
    ExportDecl,
    runtime::{Instance, ProviderRequest, ProviderResult},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClientError {
    MissingCapability,
    MissingMethod(&'static str),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingCapability => f.write_str("instance does not export the exact capability"),
            Self::MissingMethod(name) => write!(f, "instance does not export method {name}"),
        }
    }
}
impl std::error::Error for ClientError {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApplicationSource {
    Guest,
    Native,
}

/// Encode means no call was made. Call(NotStarted) means the target business
/// code did not run, even if the Driver had already received the request.
/// Decode failures preserve the actual reply for inspection.
pub enum TypedCallError<E> {
    Encode,
    Call(CallError),
    Decode(Vec<u8>),
    Application {
        source: ApplicationSource,
        error: E,
    },
    DecodeApplication {
        source: ApplicationSource,
        bytes: Vec<u8>,
    },
}

// Keep arbitrary business values and raw payloads out of default logs.
impl<E> fmt::Debug for TypedCallError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encode => f.write_str("Encode"),
            Self::Call(e) => f.debug_tuple("Call").field(e).finish(),
            Self::Decode(_) => f.write_str("Decode(..)"),
            Self::Application { source, .. } => write!(f, "Application({source:?}, ..)"),
            Self::DecodeApplication { source, .. } => {
                write!(f, "DecodeApplication({source:?}, ..)")
            }
        }
    }
}
impl<E> fmt::Display for TypedCallError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encode => f.write_str("cannot encode call arguments"),
            Self::Call(error) => error.fmt(f),
            Self::Decode(_) => f.write_str("cannot decode a successful reply"),
            Self::Application { source, .. } => {
                write!(f, "{source:?} returned an application error")
            }
            Self::DecodeApplication { source, .. } => {
                write!(f, "cannot decode {source:?} application error")
            }
        }
    }
}
impl<E> std::error::Error for TypedCallError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Call(e) => Some(e),
            _ => None,
        }
    }
}

/// Protocol errors have no typed application value. They never imply a trap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DispatchError {
    WrongCapability,
    UnknownMethod,
    Codec,
}

impl fmt::Display for DispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::WrongCapability => "request targets a different capability",
            Self::UnknownMethod => "unknown capability method",
            Self::Codec => "cannot decode the request or encode the reply",
        })
    }
}
impl std::error::Error for DispatchError {}

#[doc(hidden)]
#[derive(Clone, Debug)]
pub struct Client {
    instance: Instance,
    capability: CapabilityId,
}

impl Client {
    pub fn bind(
        instance: &Instance, name: &str, version: &str, methods: &[&'static str],
    ) -> Result<Self, ClientError> {
        let (capability, exports) = instance
            .contract()
            .exports()
            .find(|(id, _)| id.name() == name && id.version().to_string() == version)
            .ok_or(ClientError::MissingCapability)?;
        for &method in methods {
            if !exports.contains(method) {
                return Err(ClientError::MissingMethod(method));
            }
        }
        Ok(Self {
            instance: instance.clone(),
            capability: capability.clone(),
        })
    }

    pub async fn invoke<C: Codec<A> + Codec<T> + Codec<E>, A, T, E>(
        &self, method: &str, args: A,
    ) -> Result<T, TypedCallError<E>> {
        let request = C::encode(&args).map_err(|_| TypedCallError::Encode)?;
        drop(args);
        let (source, bytes) = match self.instance.call(&self.capability, method, request).await {
            Ok(bytes) => return C::decode(&bytes).map_err(|_| TypedCallError::Decode(bytes)),
            Err(CallError::Returned(ReturnedError::NativeApplication(bytes))) => {
                (ApplicationSource::Native, bytes.into_vec())
            }
            Err(CallError::Returned(ReturnedError::GuestReported(GuestError::Application(
                bytes,
            )))) => (ApplicationSource::Guest, bytes),
            Err(error) => return Err(TypedCallError::Call(error)),
        };
        Err(match C::decode(&bytes) {
            Ok(error) => TypedCallError::Application { source, error },
            Err(_) => TypedCallError::DecodeApplication { source, bytes },
        })
    }
}

#[doc(hidden)]
pub fn dispatch(
    name: &str, version: &str, request: &ProviderRequest<'_>,
    invoke: impl FnOnce() -> Result<Vec<u8>, crate::GuestError>,
) -> Result<ProviderResult<Vec<u8>>, DispatchError> {
    if request.capability.name() != name || request.capability.version().to_string() != version {
        return Err(DispatchError::WrongCapability);
    }
    match invoke() {
        Ok(bytes) => Ok(Ok(bytes)),
        Err(crate::GuestError::Application(bytes)) => Ok(Err(bytes)),
        Err(crate::GuestError::MethodDenied) => Err(DispatchError::UnknownMethod),
        Err(_) => Err(DispatchError::Codec),
    }
}
