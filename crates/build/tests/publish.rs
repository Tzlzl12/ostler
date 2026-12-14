#![cfg(feature = "files")]

use ostler_build::files::{PublishError, publish_component};
use std::fs;
use tempfile::tempdir;

// SD-T50. The destination is never removed, truncated or overwritten.
#[cfg(any(unix, windows))]
#[test]
fn occupied_destination_preserves_its_bytes_and_leaves_no_staging_entry() {
    let dir = tempdir().unwrap();
    let dest = dir.path().join("plugin-组件.wasm");
    fs::write(&dest, b"original").unwrap();
    assert!(matches!(
        publish_component(&dest, b"replacement"),
        Err(PublishError::AlreadyExists)
    ));
    assert_eq!(fs::read(&dest).unwrap(), b"original");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn dangling_symlink_is_an_existing_destination() {
    let dir = tempdir().unwrap();
    let dest = dir.path().join("existing.wasm");
    let link = dir.path().join("absent.wasm");
    std::os::unix::fs::symlink(&link, &dest).unwrap();
    assert!(matches!(
        publish_component(&dest, b"component"),
        Err(PublishError::AlreadyExists)
    ));
    assert_eq!(fs::read_link(&dest).unwrap(), link);
    assert!(!link.exists());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(any(unix, windows))]
#[test]
fn concurrent_publishers_leave_one_complete_winner_and_no_staging_entries() {
    let dir = tempdir().unwrap();
    let dest = dir.path().join("component.wasm");
    let inputs = [vec![0x19; 128 << 10], vec![0xdd; 256 << 10]];
    let start = std::sync::Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let dest = &dest;
        let start = &start;
        let writers = inputs.each_ref().map(|input| {
            scope.spawn(move || {
                start.wait();
                publish_component(dest, input)
            })
        });
        writers.map(|writer| writer.join().unwrap())
    });
    let winner = match results {
        [Ok(()), Err(PublishError::AlreadyExists)] => &inputs[0],
        [Err(PublishError::AlreadyExists), Ok(())] => &inputs[1],
        other => panic!("unexpected publish outcomes: {other:?}"),
    };
    assert_eq!(&fs::read(&dest).unwrap(), winner);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

// SD-T51. Unsupported platforms cannot fall back to a plain write or rename.
#[cfg(not(any(unix, windows)))]
#[test]
fn unsupported_platform_never_creates_a_destination() {
    let dir = tempdir().unwrap();
    let dest = dir.path().join("component.wasm");
    assert!(matches!(
        publish_component(&dest, b"component"),
        Err(PublishError::Unsupported)
    ));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}
