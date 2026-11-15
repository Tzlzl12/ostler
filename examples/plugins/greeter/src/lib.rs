//! A dedicated plugin exports inherent methods; only its reusable dependency has a trait.

#[kernel_sdk::plugin(id = "example:greeter", api_version = "1.0.0")]
mod plugin {
    use example_contracts::UppercaseClient;
    use kernel_sdk::CallError;

    #[provider]
    struct Greeter {
        #[require]
        uppercase: UppercaseClient,
    }

    #[export]
    impl Greeter {
        pub fn greet(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            let converted = self.uppercase.convert(payload)?;
            let text = std::str::from_utf8(&converted).map_err(|_| {
                CallError::Application(b"uppercase returned invalid UTF-8".to_vec())
            })?;
            Ok(format!("Hello, {text}!").into_bytes())
        }
    }
}
