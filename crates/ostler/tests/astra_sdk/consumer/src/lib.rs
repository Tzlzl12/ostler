use ostler_sdk::{GuestError, Plugin, call_raw, export_plugin};

struct State;

impl Plugin for State {
    fn new() -> Result<Self, GuestError> {
        Ok(Self)
    }
}

impl api::Probe for State {
    fn exercise(&mut self, value: u32) -> Result<u32, String> {
        if !matches!(OPT.is_bound(), Ok(false)) {
            return Err("optional alias unexpectedly bound".into());
        }
        RW.write(value).map_err(|_| "write failed")?;
        if !matches!(
            call_raw("ro", "write", b"[999]"),
            Err(GuestError::MethodDenied)
        ) {
            return Err("read-only alias did not reject write".into());
        }
        RO.read("current".into()).map_err(|_| "read failed".into())
    }
}

export_plugin! {
    state: State,
    exports: [api::Probe],
    imports: [
        RO: api::Store("ro", required, [read]),
        RW: api::Store("rw", required, [read, write]),
        OPT: api::Store("opt", optional, [])
    ]
}
