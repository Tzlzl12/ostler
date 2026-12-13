//! Read only the outer container. Nested declarations never identify the input.
use wasmparser::{Chunk, Encoding, Parser, Payload};

pub const CONTRACT: &str = "ostler.contract";
pub const BUILD: &str = "ostler.contract.build";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionError {
    WrongEncoding,
    Malformed,
    Duplicate,
    Missing,
}

impl std::fmt::Display for SectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::WrongEncoding => "wrong WebAssembly container kind",
            Self::Malformed => "malformed WebAssembly container",
            Self::Duplicate => "duplicate top-level contract section",
            Self::Missing => "missing top-level contract section",
        })
    }
}

impl std::error::Error for SectionError {}

/// Callers bound the input first. Full validation belongs to the compiler or encoder.
pub fn section(bytes: &[u8], encoding: Encoding) -> Result<&[u8], SectionError> {
    let name = match encoding {
        Encoding::Module => BUILD,
        Encoding::Component => CONTRACT,
    };
    let mut parser = Parser::new(0);
    let mut remaining = bytes;
    let mut found = None;
    loop {
        let Chunk::Parsed { consumed, payload } = parser
            .parse(remaining, true)
            .map_err(|_| SectionError::Malformed)?
        else {
            return Err(SectionError::Malformed);
        };
        remaining = &remaining[consumed..];
        match payload {
            Payload::Version {
                encoding: actual, ..
            } if actual != encoding => return Err(SectionError::WrongEncoding),
            Payload::CustomSection(s) if s.name() == name => {
                if found.replace(s.data()).is_some() {
                    return Err(SectionError::Duplicate);
                }
            }
            Payload::ModuleSection {
                unchecked_range, ..
            }
            | Payload::ComponentSection {
                unchecked_range, ..
            } => {
                // The outer parser has advanced past the child, but its range
                // is unchecked. Skip without allocating a recursive parser stack.
                let end =
                    usize::try_from(unchecked_range.end).map_err(|_| SectionError::Malformed)?;
                remaining = bytes.get(end..).ok_or(SectionError::Malformed)?;
            }
            Payload::UnknownSection { .. } => return Err(SectionError::Malformed),
            Payload::End(_) => return found.ok_or(SectionError::Missing),
            _ => {}
        }
    }
}
