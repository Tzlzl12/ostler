//! The dependency field is both the manifest source and a callable Rust client.

#[kernel_sdk::plugin]
mod plugin {
    use example_contracts::{Greeting, UppercaseClient};
    use kernel_sdk::CallError;

    #[provider]
    struct Greeter {
        #[require]
        uppercase: UppercaseClient,
    }

    #[export]
    impl Greeting for Greeter {
        fn greet(&mut self, payload: &[u8]) -> Result<Vec<u8>, CallError> {
            let converted = self.uppercase.convert(payload)?;
            let text = std::str::from_utf8(&converted).map_err(|_| {
                CallError::Application(b"uppercase returned invalid UTF-8".to_vec())
            })?;
            Ok(format!("Hello, {text}!").into_bytes())
        }
    }
}
