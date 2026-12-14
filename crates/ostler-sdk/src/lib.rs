//! Synchronous Guest access to the fixed ABI and optional typed host clients.
//! Enable the `host` feature in the native application to generate async
//! clients and Native dispatch from the same capability declarations.
//! Capability methods encode their arguments as an ordered tuple, including
//! unit for no arguments. Successful and application replies encode one value.

#[doc(hidden)]
pub mod bindings {
    wit_bindgen::generate!({
        path: "../../wit/astra",
        world: "plugin",
        pub_export_macro: true,
    });
}

use bindings::kernel::plugin::host as guest_host;
pub use guest_host::CallError as GuestError;
pub use ostler_sdk_macros::{capability, export_plugin};

/// Query the fixed binding, including a bound target that has since failed.
pub fn is_bound(alias: &str) -> Result<bool, GuestError> {
    guest_host::is_bound(alias)
}

/// Dispatch on the caller's declared alias. The host enforces the method list.
pub fn call_raw(alias: &str, method: &str, payload: &[u8]) -> Result<Vec<u8>, GuestError> {
    guest_host::call(alias, method, payload)
}

/// Each store constructs its own state. A failed init hook still permits stop.
pub trait Plugin: Sized {
    fn new() -> Result<Self, GuestError>;
    fn init(&mut self) -> Result<(), GuestError> {
        Ok(())
    }
    fn stop(&mut self) -> Result<(), GuestError> {
        Ok(())
    }
}

#[derive(Debug)]
pub enum TypedCallError<E> {
    /// No request was submitted.
    Encode,
    /// A non-application error reported through the component boundary.
    Transport(GuestError),
    /// The call returned successfully, but the reply did not decode.
    Decode(Vec<u8>),
    Application(E),
    /// The peer reported an application error in an unexpected format.
    DecodeApplication(Vec<u8>),
}

#[derive(Debug)]
pub struct CodecError;

/// Implement this for each argument tuple, result and application error.
/// The decoder is responsible for consuming the entire message.
pub trait Codec<T> {
    fn encode(value: &T) -> Result<Vec<u8>, CodecError>;
    fn decode(bytes: &[u8]) -> Result<T, CodecError>;
}

#[cfg(feature = "json")]
pub struct Json;

#[cfg(feature = "json")]
impl<T: serde::Serialize + serde::de::DeserializeOwned> Codec<T> for Json {
    fn encode(value: &T) -> Result<Vec<u8>, CodecError> {
        serde_json::to_vec(value).map_err(|_| CodecError)
    }
    fn decode(bytes: &[u8]) -> Result<T, CodecError> {
        serde_json::from_slice(bytes).map_err(|_| CodecError)
    }
}

#[doc(hidden)]
pub mod glue;

/// Typed clients over the same Instance calls used by dynamic hosts.
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
pub mod host;

// Evaluate the feature in the SDK, never in the unrelated interface crate.
// The same capability source can be compiled in separate host and Guest graphs.
#[doc(hidden)]
#[macro_export]
#[cfg(all(feature = "host", not(target_arch = "wasm32")))]
macro_rules! __ostler_host {
    ($($item:item)*) => { $($item)* };
}

#[doc(hidden)]
#[macro_export]
#[cfg(not(all(feature = "host", not(target_arch = "wasm32"))))]
macro_rules! __ostler_host {
    ($($item:item)*) => {};
}
