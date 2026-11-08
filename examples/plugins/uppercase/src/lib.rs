//! UTF-8 bytes in, Unicode uppercase UTF-8 bytes out. No handwritten manifest.

#[kernel_sdk::plugin(id = "example.uppercase", version = "1.0.0", state = Uppercase)]
mod plugin {
    #[derive(Default)]
    struct Uppercase;

    #[export]
    mod commands {
        use super::Uppercase;
        use kernel_sdk::CallError;

        #[provide]
        type Api = example_contracts::UppercaseClient;

        impl Uppercase {
            fn convert(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
                let text = std::str::from_utf8(payload)
                    .map_err(|_| CallError::Application(b"payload must be UTF-8".to_vec()))?;
                Ok(text.to_uppercase().into_bytes())
            }
        }
    }
}
