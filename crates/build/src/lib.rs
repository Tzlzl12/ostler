//! Byte-to-byte component construction. A successful build is not Engine admission.
//! The optional `files` feature adds synchronous host-side file helpers.

#[cfg(feature = "files")]
mod publish;
#[cfg(feature = "files")]
mod read;

/// Bounded reads and no-replace publication for paths selected by a trusted host.
/// These helpers do not authorize paths, isolate hostile filesystems or guarantee
/// persistence across a power failure. Keep one reader through discovery and
/// reinspection so both phases draw from the same byte budget.
#[cfg(feature = "files")]
pub mod files {
    pub use super::publish::{PublishError, publish_component};
    pub use super::read::{ReadError, ReadLimits, SourceReader};
}

use ostler_contract::{ContractError, ContractLimits, binary, decode};
use wasm_encoder::{ComponentSection, CustomSection};
use wasmparser::{Encoding, Validator};

#[derive(Clone, Debug)]
pub struct BuildOptions {
    pub max_input_bytes: usize,
    pub max_output_bytes: usize,
    pub contract: ContractLimits,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self {
            max_input_bytes: 4 << 20,
            max_output_bytes: 4 << 20,
            contract: ContractLimits::default(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    #[error("core module exceeds input limit")]
    InputLimit,
    #[error("component exceeds output limit")]
    OutputLimit,
    #[error(transparent)]
    Section(#[from] binary::SectionError),
    #[error(transparent)]
    Contract(#[from] ContractError),
    #[error("component encoding failed: {0}")]
    Encoding(String),
    #[error("encoder produced an unexpected top-level contract")]
    ExistingContract,
    #[error("component validation failed: {0}")]
    Validation(#[from] wasmparser::BinaryReaderError),
    #[error("embedded contract differs from the original build marker")]
    ChangedContract,
}

pub fn componentize(core: &[u8], options: &BuildOptions) -> Result<Vec<u8>, BuildError> {
    if core.len() > options.max_input_bytes {
        return Err(BuildError::InputLimit);
    }
    let marker = binary::section(core, Encoding::Module)?;
    let descriptor = decode(marker, &options.contract)?;
    // ComponentEncoder owns its temporary output. The cap bounds the result.
    let mut output = wit_component::ComponentEncoder::default()
        .module(core)
        .and_then(|encoder| encoder.encode())
        .map_err(|err| BuildError::Encoding(err.to_string().chars().take(512).collect()))?;
    let mut suffix = Vec::new();
    CustomSection {
        name: binary::CONTRACT.into(),
        data: marker.into(),
    }
    .append_to_component(&mut suffix);
    if output
        .len()
        .checked_add(suffix.len())
        .is_none_or(|n| n > options.max_output_bytes)
    {
        return Err(BuildError::OutputLimit);
    }
    match binary::section(&output, Encoding::Component) {
        Err(binary::SectionError::Missing) => {}
        Ok(_) => return Err(BuildError::ExistingContract),
        Err(e) => return Err(e.into()),
    }
    output.extend_from_slice(&suffix);
    Validator::new().validate_all(&output)?;
    let actual = binary::section(&output, Encoding::Component)?;
    if decode(actual, &options.contract)? != descriptor {
        return Err(BuildError::ChangedContract);
    }
    Ok(output)
}
