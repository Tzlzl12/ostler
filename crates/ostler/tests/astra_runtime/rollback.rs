//! An empty Store makes Init fail partway. An initialized Store activates
//! forwarding, so the same real Guest also exercises a three-level DAG.
use ostler_sdk::{GuestError, Plugin, export_plugin};

struct Forwarder {
    ready: bool,
}

impl Plugin for Forwarder {
    fn new() -> Result<Self, GuestError> {
        Ok(Self { ready: false })
    }

    fn init(&mut self) -> Result<(), GuestError> {
        if TARGET.read("current".into()).unwrap() == 0 {
            assert_eq!(TARGET.write(41).unwrap(), 41);
            return Err(GuestError::Application(b"init failed".to_vec()));
        }
        self.ready = true;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), GuestError> {
        if self.ready {
            return Ok(());
        }
        assert_eq!(TARGET.read("current".into()).unwrap(), 41);
        assert_eq!(TARGET.write(42).unwrap(), 42);
        Err(GuestError::Application(b"rollback failed".to_vec()))
    }
}

impl api::Store for Forwarder {
    fn read(&mut self, key: String) -> Result<u32, String> {
        match key.as_str() {
            "spin" => {
                // Tell the host the call actually began before burning Fuel.
                TARGET.write(77).map_err(|_| "missing target")?;
                loop {
                    core::hint::spin_loop();
                }
            }
            "grow" => Ok(core::arch::wasm32::memory_grow::<0>(129) as u32),
            "local" => Ok(100),
            _ => TARGET.read(key).map_err(|_| "target failed".into()),
        }
    }

    fn write(&mut self, value: u32) -> Result<u32, String> {
        TARGET.write(value).map_err(|_| "target failed".into())
    }
}

export_plugin! {
    state: Forwarder,
    exports: [api::Store],
    imports: [TARGET: api::Store("target", required, [read, write])]
}
