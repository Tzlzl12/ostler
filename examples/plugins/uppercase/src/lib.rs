//! A standalone plugin: UTF-8 bytes in, Unicode uppercase UTF-8 bytes out.

use kernel_sdk::{CallError, Plugin};

#[derive(Default)]
struct Uppercase;

impl Plugin for Uppercase {
    fn call(
        &mut self, capability: &str, method: &str, payload: &[u8],
    ) -> Result<Vec<u8>, CallError> {
        if capability != "example:uppercase" || method != "convert" {
            return Err(CallError::Application(
                b"unsupported uppercase request".to_vec(),
            ));
        }
        let text = std::str::from_utf8(payload)
            .map_err(|_| CallError::Application(b"payload must be UTF-8".to_vec()))?;
        Ok(text.to_uppercase().into_bytes())
    }
}

kernel_sdk::register_plugin!(Uppercase);
