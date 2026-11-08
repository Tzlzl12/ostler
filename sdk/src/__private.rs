//! Cross-crate expansion support, not a second author API or an authority boundary.

use crate::CallError;

pub trait ContractClient: Sized {
    const ID: &'static str;
    const VERSION: &'static str;
    const ID_TOML: &'static str;
    const VERSION_TOML: &'static str;
    const METHODS: &'static [&'static str];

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

pub const fn str_eq(left: &str, right: &str) -> bool {
    let left = left.as_bytes();
    let right = right.as_bytes();
    if left.len() != right.len() {
        return false;
    }
    let mut i = 0;
    while i < left.len() {
        if left[i] != right[i] {
            return false;
        }
        i += 1;
    }
    true
}

pub const fn assert_methods(expected: &[&str], actual: &[&str]) {
    assert!(
        expected.len() == actual.len(),
        "exported methods must match the provided Rust interface"
    );
    let mut i = 0;
    while i < expected.len() {
        let mut found = false;
        let mut j = 0;
        while j < actual.len() {
            if str_eq(expected[i], actual[j]) {
                found = true;
            }
            j += 1;
        }
        assert!(found, "missing method from the provided Rust interface");
        i += 1;
    }
}
