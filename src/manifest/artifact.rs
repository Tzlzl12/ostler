//! Build-output metadata extraction. Parsing never instantiates or executes Wasm.

use wasmparser::{Parser, Payload};

use super::Manifest;
use crate::{Error, Result};

const SECTION: &str = "kernel.plugin.manifest.v1";
const MAX_METADATA_BYTES: usize = 64 * 1024;

impl Manifest {
    /// Read the contract emitted by the Rust author macros from a core module or
    /// component (including its nested core module). Missing or ambiguous metadata
    /// is an error: there is no handwritten-manifest fallback during packaging.
    /// This does not fully validate code or the transport ABI, nor prove business
    /// compatibility; installation still performs normal component validation.
    pub fn from_wasm(bytes: &[u8]) -> Result<Self> {
        let mut manifest = None;
        for payload in Parser::new(0).parse_all(bytes) {
            let payload = payload.map_err(|error| Error::InvalidManifest(error.to_string()))?;
            if let Payload::CustomSection(section) = payload
                && section.name() == SECTION
            {
                if manifest.is_some() {
                    return Err(Error::InvalidManifest(
                        "multiple embedded plugin manifests".into(),
                    ));
                }
                if section.data().len() > MAX_METADATA_BYTES {
                    return Err(Error::InvalidManifest(
                        "embedded plugin manifest exceeds 64 KiB".into(),
                    ));
                }
                let text = std::str::from_utf8(section.data())
                    .map_err(|error| Error::InvalidManifest(error.to_string()))?;
                manifest = Some(Self::parse(text)?);
            }
        }
        manifest.ok_or_else(|| {
            Error::InvalidManifest(
                "missing embedded plugin manifest; build with kernel_sdk::plugin".into(),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(metadata: &str) -> String {
        format!(
            r#"(module (@custom "{SECTION}" {metadata:?}) (func $start unreachable) (start $start))"#
        )
    }

    #[test]
    fn reads_core_and_nested_component_without_executing_start() {
        let text = "id = \"p\"\nversion = \"1.0.0\"\n";
        let core = module(text);
        let expected = Manifest::parse(text).unwrap();
        assert_eq!(
            Manifest::from_wasm(&wat::parse_str(&core).unwrap()).unwrap(),
            expected
        );
        let nested = format!(
            "(component {})",
            core.replacen("(module", "(core module", 1)
        );
        assert_eq!(
            Manifest::from_wasm(&wat::parse_str(nested).unwrap()).unwrap(),
            expected
        );
    }

    #[test]
    fn rejects_missing_duplicate_invalid_and_oversized_metadata() {
        assert!(Manifest::from_wasm(&wat::parse_str("(module)").unwrap()).is_err());
        assert!(Manifest::from_wasm(b"not wasm").is_err());
        assert!(Manifest::from_wasm(&wat::parse_str(module("id = 1")).unwrap()).is_err());
        let core = module("id = \"p\"\nversion = \"1.0.0\"\n");
        let core = core.replacen("(module", "(core module", 1);
        let ambiguous = format!("(component {core} {core})");
        assert!(
            matches!(Manifest::from_wasm(&wat::parse_str(ambiguous).unwrap()), Err(Error::InvalidManifest(message)) if message.contains("multiple"))
        );
        let oversized = format!("#{}", "x".repeat(MAX_METADATA_BYTES));
        assert!(
            matches!(Manifest::from_wasm(&wat::parse_str(module(&oversized)).unwrap()), Err(Error::InvalidManifest(message)) if message.contains("64 KiB"))
        );
    }
}
