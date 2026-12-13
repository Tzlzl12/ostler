use ostler_sdk::{GuestError, Plugin, export_plugin};

struct State(u32);

impl Plugin for State {
    fn new() -> Result<Self, GuestError> {
        Ok(Self(0))
    }

    fn stop(&mut self) -> Result<(), GuestError> {
        if self.0 == 99 {
            return Err(GuestError::Application(b"stop failed".to_vec()));
        }
        Ok(())
    }
}

impl api::Store for State {
    fn read(&mut self, key: String) -> Result<u32, String> {
        match key.as_str() {
            "trap" => core::arch::wasm32::unreachable(),
            "error" => Err("application".into()),
            _ => Ok(self.0),
        }
    }

    fn write(&mut self, value: u32) -> Result<u32, String> {
        self.0 = value;
        Ok(value)
    }
}

impl api::OtherStore for State {
    fn read(&mut self, _key: String) -> Result<u32, String> {
        Ok(200)
    }
}

export_plugin! {
    state: State,
    exports: [api::Store, api::OtherStore],
    imports: []
}
