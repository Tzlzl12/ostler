use ostler_sdk::{Json, capability};

#[capability(name="store", version="1.0.0+one", codec=Json)]
pub trait Store {
    #[wire("read-key")]
    fn read(&mut self, key: String) -> Result<u32, String>;
    fn write(&mut self, value: u32) -> Result<u32, String>;
}

#[capability(name="store", version="1.0.0+two", codec=Json)]
pub trait OtherStore {
    #[wire("read-key")]
    fn read(&mut self, key: String) -> Result<u32, String>;
}

#[capability(name="probe", version="1.0.0-rc.1+guest", codec=Json)]
pub trait Probe {
    fn exercise(&mut self, value: u32) -> Result<u32, String>;
}
