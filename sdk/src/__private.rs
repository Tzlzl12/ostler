//! Cross-crate expansion support, not a second author API or an authority boundary.
//!
//! Manifest-generated source also implements `Contract` and `ContractClient`.
//! These are cross-crate source dependencies, not frozen pre-publication APIs.
//! Changes must migrate SDK, generator, consumers and guidance together, without
//! shims for superseded pre-publication designs. The currently verified
//! generator/SDK combination uses kernel-sdk 0.1.0 from the same repository
//! revision; the version number alone does not identify unpublished revisions.

use crate::{CallError, Client};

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
    fn __from_client(client: Client) -> Self;
}

/// Manifest and injection contract for a `#[require]` field.
pub trait Dependency: Sized {
    const ID_TOML: &'static str;
    const VERSION_TOML: &'static str;
    const OPTIONAL_TOML: &'static str;

    fn __resolve(alias: &str) -> Result<Self, CallError>;
}

impl<T: ContractClient> Dependency for T {
    const ID_TOML: &'static str = T::ID_TOML;
    const VERSION_TOML: &'static str = T::VERSION_TOML;
    const OPTIONAL_TOML: &'static str = "";

    fn __resolve(alias: &str) -> Result<Self, CallError> {
        Client::resolve(alias)?
            .map(T::__from_client)
            .ok_or_else(|| CallError::NotBound(alias.into()))
    }
}

impl<T: ContractClient> Dependency for Option<T> {
    const ID_TOML: &'static str = T::ID_TOML;
    const VERSION_TOML: &'static str = T::VERSION_TOML;
    const OPTIONAL_TOML: &'static str = "optional = true\n";

    fn __resolve(alias: &str) -> Result<Self, CallError> {
        Ok(Client::resolve(alias)?.map(T::__from_client))
    }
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
