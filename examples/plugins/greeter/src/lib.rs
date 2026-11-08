//! The injected dependency is both a callable Rust type and the manifest source.

#[kernel_sdk::plugin(id = "example.greeter", version = "1.0.0", state = Greeter)]
mod plugin {
    #[derive(Default)]
    struct Greeter;

    #[export]
    mod commands {
        use super::Greeter;
        use kernel_sdk::CallError;

        #[provide]
        type Api = example_contracts::GreetingClient;
        #[require]
        type Uppercase = example_contracts::UppercaseClient;

        impl Greeter {
            fn greet(
                &mut self, uppercase: Uppercase, payload: &[u8],
            ) -> Result<Vec<u8>, CallError> {
                let converted = uppercase.convert(payload)?;
                let text = std::str::from_utf8(&converted).map_err(|_| {
                    CallError::Application(b"uppercase returned invalid UTF-8".to_vec())
                })?;
                Ok(format!("Hello, {text}!").into_bytes())
            }
        }
    }
}
