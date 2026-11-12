//! Cross-crate expansion support, not a second author API or an authority boundary.
//!
//! Manifest-generated source also implements `Contract` and `ContractClient`.
//! Their hidden location does not make them freely changeable implementation
//! details: they are a source-compatibility boundary for distributed clients.
//! Breaking changes must coordinate SDK, generator and release guidance updates,
//! including whether existing clients need regeneration. The currently verified
//! generator/SDK combination uses kernel-sdk 0.1.0; other versions are not implied.

use crate::CallError;

/// Compile-time contract description. Implemented for `dyn Interface` so another
/// crate can name the trait, including re-exports and aliases, without guessing
/// a client path. There is no runtime trait object.
pub trait Contract {
    const ID: &'static str;
    const VERSION: &'static str;
    const ID_TOML: &'static str;
    const VERSION_TOML: &'static str;
}

pub trait ContractClient: Contract + Sized {
    fn __resolve(alias: &str) -> Result<Self, CallError>;
}

pub const fn concat_len(parts: &[&str]) -> usize {
    let mut len = 0;
    let mut i = 0;
    while i < parts.len() {
        len += parts[i].len();
        i += 1;
    }
    len
}

// Only concatenation is done in const evaluation. TOML escaping belongs to the
// macro's existing TOML serializer, not a second handwritten serializer here.
pub const fn concat<const N: usize>(parts: &[&str]) -> [u8; N] {
    let mut out = [0; N];
    let mut offset = 0;
    let mut i = 0;
    while i < parts.len() {
        let bytes = parts[i].as_bytes();
        let mut j = 0;
        while j < bytes.len() {
            out[offset] = bytes[j];
            offset += 1;
            j += 1;
        }
        i += 1;
    }
    assert!(offset == N);
    out
}
