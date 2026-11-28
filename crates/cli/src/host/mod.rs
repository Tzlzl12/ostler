mod description;
mod discovery;
mod invocation;
mod payload;

use std::{
    error::Error,
    fs::{self, File},
    io::Read,
    path::Path,
};

use serde::de::DeserializeOwned;

pub(crate) use description::{Encoding, Parameter};
pub(crate) use discovery::{Tool, discover, tools};
pub(crate) use invocation::{InvocationOutcome, execute_tool, invoke};
pub(crate) use payload::JsonArguments;

type HostResult<T> = Result<T, Box<dyn Error>>;

fn read_toml<T: DeserializeOwned>(path: &Path) -> HostResult<T> {
    const MAX_TEXT_BYTES: u64 = 64 * 1024;

    let read = || -> HostResult<T> {
        // Check stable local paths before opening so a named pipe cannot block discovery.
        if !fs::metadata(path)?.is_file() {
            return Err("not a regular file".into());
        }
        let file = File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err("not a regular file".into());
        }
        let mut bytes = Vec::new();
        file.take(MAX_TEXT_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_TEXT_BYTES {
            return Err(format!("file exceeds {MAX_TEXT_BYTES} bytes").into());
        }
        Ok(toml::from_str(std::str::from_utf8(&bytes)?)?)
    };
    read().map_err(|error| format!("{}: {error}", path.display()).into())
}

fn check_format_version(path: &Path, version: i64) -> HostResult<()> {
    if version != 1 {
        return Err(format!("{}: unsupported format_version {version}", path.display()).into());
    }
    Ok(())
}
