//! Shared protocol identities and callable Rust clients, not provider implementations.

use kernel_sdk::CallError;

#[kernel_sdk::interface(id = "example:uppercase", version = "1.0.0")]
pub trait Uppercase {
    fn convert(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError>;
}

#[kernel_sdk::interface(id = "example:greeter", version = "1.0.0")]
pub trait Greeting {
    fn greet(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError>;
}
