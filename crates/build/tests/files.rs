#![cfg(feature = "files")]

use ostler_build::files::{ReadError, ReadLimits, SourceReader};
use std::fs;
use tempfile::tempdir;

fn limits(component: usize, total: u64) -> ReadLimits {
    ReadLimits {
        max_component_bytes: component,
        max_total_read_bytes: total,
        max_retained_source_bytes: component + 1,
    }
}

#[test]
fn defaults_cover_one_full_component_and_its_probe() {
    const MIB: usize = 1 << 20;
    let defaults = ReadLimits::default();
    assert_eq!(defaults.max_component_bytes, 4 * MIB);
    assert_eq!(defaults.max_total_read_bytes, 128 * (MIB as u64));
    assert_eq!(defaults.max_retained_source_bytes, 4 * MIB + 1);
    for invalid in [
        ReadLimits {
            max_retained_source_bytes: 4 * MIB,
            ..defaults
        },
        ReadLimits {
            max_component_bytes: usize::MAX,
            max_retained_source_bytes: usize::MAX,
            ..defaults
        },
    ] {
        assert!(matches!(
            SourceReader::new(invalid),
            Err(ReadError::InvalidLimits)
        ));
    }

    let dir = tempdir().unwrap();
    let path = dir.path().join("full.wasm");
    fs::File::create(&path)
        .unwrap()
        .set_len(4 * MIB as u64)
        .unwrap();
    let mut reader = SourceReader::default();
    for _ in 0..2 {
        let size = reader.with_component(&path, |bytes| bytes.len()).unwrap();
        assert_eq!(size, 4 * MIB);
    }
    assert_eq!(reader.bytes_read(), 8 * MIB as u64);
}

// SD-T44. For an oversized file, only the minimum witnessed size is promised.
#[test]
fn the_probe_is_a_lower_bound_and_oversize_never_reaches_inspection() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("oversize.wasm");
    let mut reader = SourceReader::new(limits(8, 128)).unwrap();
    for len in [9, 64] {
        fs::write(&path, vec![0; len]).unwrap();
        let result = reader.with_component(&path, |_| panic!("inspected an oversized source"));
        assert!(matches!(
            result,
            Err(ReadError::TooLarge {
                limit: 8,
                at_least: 9
            })
        ));
    }
    assert!(reader.bytes_read() <= 18);
}

// SD-T45. Linux exposes this opened regular file with a zero length hint.
#[cfg(target_os = "linux")]
#[test]
fn zero_metadata_length_does_not_hide_bytes_or_skip_the_probe() {
    let path = "/proc/self/maps";
    let metadata = fs::metadata(path).unwrap();
    assert!(metadata.is_file());
    assert_eq!(metadata.len(), 0);

    let mut reader = SourceReader::new(limits(8, 64)).unwrap();
    let result = reader.with_component(path, |_| panic!("inspected an oversized source"));
    assert!(matches!(
        result,
        Err(ReadError::TooLarge {
            limit: 8,
            at_least: 9
        })
    ));
    assert_eq!(reader.bytes_read(), 9);
}

// SD-T46/47. Exhaustion at the nominal end of a file cannot fabricate EOF.
#[test]
fn cumulative_exhaustion_never_returns_a_partial_or_unconfirmed_source() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("source.wasm");
    fs::write(&path, b"abcdefgh").unwrap();
    let mut reader = SourceReader::new(limits(8, 16)).unwrap();
    reader
        .with_component(&path, |bytes| assert_eq!(bytes, b"abcdefgh"))
        .unwrap();
    assert_eq!(reader.bytes_read(), 8);

    let result = reader.with_component(&path, |_| panic!("inspection requires observed EOF"));
    assert!(matches!(
        result,
        Err(ReadError::BudgetExhausted {
            limit: 16,
            read: 16
        })
    ));
    fs::write(&path, []).unwrap();
    let result = reader.with_component(&path, |_| panic!("inspection requires observed EOF"));
    assert!(matches!(
        result,
        Err(ReadError::BudgetExhausted {
            limit: 16,
            read: 16
        })
    ));
    assert_eq!(reader.bytes_read(), 16);
}

#[test]
fn opening_a_missing_or_nonregular_source_never_invokes_inspection() {
    let dir = tempdir().unwrap();
    let mut reader = SourceReader::default();
    let missing = reader.with_component(dir.path().join("missing"), |_| panic!("missing source"));
    assert!(
        matches!(missing, Err(ReadError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound)
    );

    let directory = reader.with_component(dir.path(), |_| panic!("source is a directory"));
    #[cfg(unix)]
    assert!(matches!(directory, Err(ReadError::NotRegularFile)));
    #[cfg(not(unix))]
    assert!(matches!(
        directory,
        Err(ReadError::NotRegularFile | ReadError::Io(_))
    ));
    assert_eq!(reader.bytes_read(), 0);
}
