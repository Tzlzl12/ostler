//! UTF-8 bytes in, Unicode uppercase UTF-8 bytes out. No handwritten manifest.

#[kernel_sdk::plugin]
mod plugin {
    use example_contracts::Uppercase;
    use kernel_sdk::CallError;

    #[provider]
    struct UppercaseProvider;

    #[export]
    impl Uppercase for UppercaseProvider {
        fn convert(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            let text = std::str::from_utf8(payload)
                .map_err(|_| CallError::Application(b"payload must be UTF-8".to_vec()))?;
            Ok(text.to_uppercase().into_bytes())
        }
    }
}
