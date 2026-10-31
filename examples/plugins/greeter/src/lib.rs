//! The greeting depends on another plugin; this plugin does not change case.

use kernel_sdk::{CallError, Client, Plugin};

#[derive(Default)]
struct Greeter;

impl Plugin for Greeter {
    fn call(
        &mut self, capability: &str, method: &str, payload: &[u8],
    ) -> Result<Vec<u8>, CallError> {
        if capability != "example:greeter" || method != "greet" {
            return Err(CallError::Application(
                b"unsupported greeter request".to_vec(),
            ));
        }
        let uppercase =
            Client::resolve("uppercase")?.ok_or_else(|| CallError::NotBound("uppercase".into()))?;
        let converted = uppercase.call("convert", payload)?;
        let text = std::str::from_utf8(&converted)
            .map_err(|_| CallError::Application(b"uppercase returned invalid UTF-8".to_vec()))?;
        Ok(format!("Hello, {text}!").into_bytes())
    }
}

kernel_sdk::register_plugin!(Greeter);
