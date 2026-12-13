//! The host holds this dependency across the activation deadline.
use ostler_sdk::{GuestError, Plugin, export_plugin};

struct LateInit;

impl Plugin for LateInit {
    fn new() -> Result<Self, GuestError> {
        Ok(Self)
    }

    fn init(&mut self) -> Result<(), GuestError> {
        let _ = TARGET.write(1);
        Err(GuestError::Application(vec![42; 32]))
    }
}

impl api::Store for LateInit {
    fn read(&mut self, _: String) -> Result<u32, String> {
        unreachable!()
    }

    fn write(&mut self, _: u32) -> Result<u32, String> {
        unreachable!()
    }
}

export_plugin! {
    state: LateInit,
    exports: [api::Store],
    imports: [TARGET: api::Store("target", required, [write])]
}
