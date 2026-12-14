use super::*;

// SD-T51. The destination is absent, so a fallback ordinary write or rename
// would incorrectly succeed here. The injected error uses the real commit path.
#[test]
fn unsupported_commit_cleans_staging_without_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("component.wasm");
    let result = publish_with(
        &target,
        b"complete",
        |staging, destination| {
            assert_eq!(destination, target);
            assert_eq!(staging.parent(), target.parent());
            assert_eq!(fs::read(staging).unwrap(), b"complete");
            Err(io::ErrorKind::Unsupported.into())
        },
        |_| panic!("unsupported commit entered post-commit cleanup"),
    );
    assert!(matches!(result, Err(PublishError::Unsupported)));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[cfg(target_os = "linux")]
#[test]
fn linux_distinguishes_an_unavailable_link_from_destination_access_denied() {
    use rustix::io::Errno;

    assert!(matches!(
        classify_link_error(io::Error::from_raw_os_error(Errno::PERM.raw_os_error())),
        PublishError::Unsupported
    ));
    assert!(matches!(
        classify_link_error(io::Error::from_raw_os_error(Errno::ACCESS.raw_os_error())),
        PublishError::NotPublished(error) if error.raw_os_error() == Some(Errno::ACCESS.raw_os_error())
    ));
}

// SD-T52. Commit with the actual filesystem primitive and manufacture an
// unlink failure after verifying that the destination already exists.
#[test]
fn cleanup_failure_after_commit_reports_published_and_preserves_destination() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("component.wasm");
    let mut failed_path = None;
    let result = publish_with(
        &target,
        b"published bytes",
        |staging, destination| fs::hard_link(staging, destination),
        |staging| {
            assert_eq!(fs::read(&target).unwrap(), b"published bytes");
            fs::remove_file(&staging).unwrap();
            fs::create_dir(&staging).unwrap();
            failed_path = Some(staging.to_path_buf());
            staging.close()
        },
    );
    assert!(matches!(
        result,
        Err(PublishError::PublishedCleanupFailed(_))
    ));
    assert_eq!(fs::read(&target).unwrap(), b"published bytes");
    assert!(failed_path.unwrap().is_dir());
}

#[test]
fn ambiguous_commit_response_never_rolls_back_the_destination() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("component.wasm");
    let result = publish_with(
        &target,
        b"complete",
        |staging, destination| {
            fs::hard_link(staging, destination)?;
            Err(io::Error::other("commit acknowledgement was lost"))
        },
        |_| panic!("unknown commit entered confirmed post-commit cleanup"),
    );
    assert!(matches!(
        result,
        Err(PublishError::OutcomeUnknown(error)) if error.kind() == io::ErrorKind::Other
    ));
    assert_eq!(fs::read(&target).unwrap(), b"complete");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
