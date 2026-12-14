//! Bounded, sequential reading of component sources by host-side tools.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// Limits shared by all reads performed by one source reader.
#[derive(Clone, Copy, Debug)]
pub struct ReadLimits {
    pub max_component_bytes: usize,
    /// Shared across discovery and reinspection. A positive balance is
    /// required to check EOF, even when the probe would return no bytes.
    pub max_total_read_bytes: u64,
    /// Must accommodate the component and one overflow probe byte.
    pub max_retained_source_bytes: usize,
}

impl Default for ReadLimits {
    fn default() -> Self {
        Self {
            max_component_bytes: 4 << 20,
            max_total_read_bytes: 128 << 20,
            max_retained_source_bytes: (4 << 20) + 1,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error("invalid source read limits")]
    InvalidLimits,
    #[error("source is not a regular file")]
    NotRegularFile,
    #[error("source exceeds {limit} bytes (at least {at_least} bytes)")]
    TooLarge { limit: usize, at_least: usize },
    #[error("source read budget of {limit} bytes exhausted after {read} bytes")]
    BudgetExhausted { limit: u64, read: u64 },
    #[error("could not allocate source buffer")]
    Allocation(#[source] std::collections::TryReserveError),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Serializes reads and accounts for every byte, including unsuccessful reads.
#[derive(Debug)]
pub struct SourceReader {
    limits: ReadLimits,
    bytes_read: u64,
}

impl Default for SourceReader {
    fn default() -> Self {
        Self::new(ReadLimits::default()).expect("default read limits are valid")
    }
}

impl SourceReader {
    pub fn new(limits: ReadLimits) -> Result<Self, ReadError> {
        let capacity = limits
            .max_component_bytes
            .checked_add(1)
            .ok_or(ReadError::InvalidLimits)?;
        if limits.max_retained_source_bytes < capacity {
            return Err(ReadError::InvalidLimits);
        }
        Ok(Self {
            limits,
            bytes_read: 0,
        })
    }

    pub fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    /// The input buffer is borrowed only for the duration of `inspect`.
    /// The exclusive borrow serializes reads. Copies made by the callback
    /// belong to the caller and do not count towards this reader's buffer.
    pub fn with_component<T>(
        &mut self, path: impl AsRef<Path>, inspect: impl FnOnce(&[u8]) -> T,
    ) -> Result<T, ReadError> {
        let file = open_source(path.as_ref())?;
        if !file.metadata()?.is_file() {
            return Err(ReadError::NotRegularFile);
        }
        self.read_component(file, inspect)
    }

    // Generic over Read so error paths and accounting can be checked independently
    // of filesystem behavior. Only an actual zero-byte read establishes EOF.
    fn read_component<T>(
        &mut self, mut source: impl Read, inspect: impl FnOnce(&[u8]) -> T,
    ) -> Result<T, ReadError> {
        let cap = self.limits.max_component_bytes;
        let probe_cap = cap + 1; // Checked when constructing the reader.
        let mut bytes = Vec::new();
        let mut filled = 0;
        loop {
            let remaining = self.limits.max_total_read_bytes - self.bytes_read;
            if remaining == 0 {
                return Err(ReadError::BudgetExhausted {
                    limit: self.limits.max_total_read_bytes,
                    read: self.bytes_read,
                });
            }
            if filled == bytes.len() {
                // Grow geometrically, but never reserve past the probe or
                // the remaining budget. Short reads reuse the unfilled tail.
                let remaining = usize::try_from(remaining).unwrap_or(usize::MAX);
                let growth = filled.max(8192).min(probe_cap - filled).min(remaining);
                bytes
                    .try_reserve_exact(growth)
                    .map_err(ReadError::Allocation)?;
                bytes.resize(filled + growth, 0);
            }
            match source.read(&mut bytes[filled..]) {
                Ok(0) => return Ok(inspect(&bytes[..filled])),
                Ok(count) => {
                    filled += count;
                    self.bytes_read += count as u64;
                    if filled > cap {
                        return Err(ReadError::TooLarge {
                            limit: cap,
                            at_least: filled,
                        });
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(ReadError::Io(err)),
            }
        }
    }
}

#[cfg(unix)]
fn open_source(path: &Path) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags, open};
    let fd = open(
        path,
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    Ok(File::from(fd))
}

#[cfg(not(unix))]
fn open_source(path: &Path) -> io::Result<File> {
    File::open(path)
}

#[cfg(test)]
mod tests;
