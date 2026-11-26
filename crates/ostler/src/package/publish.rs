//! Commit a complete staged directory without replacing any destination object.
//!
//! Parents must be trusted and stable. This is neither a sandbox nor a durability
//! protocol; in particular, cross-device moves never fall back to copying.

use std::{io, path::Path};

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn publish(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};

    // On Apple, rustix maps NOREPLACE to RENAME_EXCL and calls renameatx_np.
    // Its missing-symbol path rejects nonempty flags rather than using rename.
    renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).map_err(unix_error)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn unix_error(error: rustix::io::Errno) -> io::Error {
    use rustix::io::Errno;

    if error == Errno::NOSYS || error == Errno::NOTSUP || error == Errno::OPNOTSUPP {
        io::Error::new(io::ErrorKind::Unsupported, io::Error::from(error))
    } else {
        // EINVAL can mean unsupported flags, but also an invalid rename (such
        // as moving a parent into its child). Do not mislabel genuine bad input.
        // EXDEV and all other errors retain their original OS codes.
        error.into()
    }
}

#[cfg(windows)]
pub(super) fn publish(from: &Path, to: &Path) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    let from_wide = windows_path(from)?;
    let to_wide = windows_path(to)?;
    // SAFETY: both buffers are NUL-terminated UTF-16 without interior NULs and
    // stay alive throughout the call. No OS handles are created or retained.
    // The caller must close its staging write handles before publishing.
    let result = unsafe { MoveFileExW(from_wide.as_ptr(), to_wide.as_ptr(), 0) };
    if result == 0 {
        // Capture immediately, before metadata lookup or any other OS calls.
        Err(windows_error(io::Error::last_os_error(), to))
    } else {
        Ok(())
    }
}

#[cfg(windows)]
fn windows_path(path: &Path) -> io::Result<Vec<u16>> {
    use std::{os::windows::ffi::OsStrExt, path::Prefix};

    if path.as_os_str().encode_wide().any(|unit| unit == 0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "package publication path contains an embedded NUL",
        ));
    }

    // Resolve drive-relative/root-relative paths and ordinary `.`/`..` before
    // adding the verbatim prefix, whose Win32 normalization rules differ.
    // Unlike canonicalize, absolute does not require the destination to exist.
    let absolute = std::path::absolute(path)?;
    let prefix = match absolute.components().next() {
        Some(std::path::Component::Prefix(prefix)) => prefix.kind(),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "package publication requires an absolute Windows filesystem path",
            ));
        }
    };
    let wide = absolute.as_os_str().encode_wide();
    let mut result: Vec<u16> = match prefix {
        Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(_, _) | Prefix::Verbatim(_) => wide.collect(),
        Prefix::Disk(_) => "\\\\?\\".encode_utf16().chain(wide).collect(),
        Prefix::UNC(_, _) => "\\\\?\\UNC\\".encode_utf16().chain(wide.skip(2)).collect(),
        Prefix::DeviceNS(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "package publication does not accept Windows device namespace paths",
            ));
        }
    };
    result.push(0);
    Ok(result)
}

#[cfg(windows)]
fn windows_error(error: io::Error, to: &Path) -> io::Error {
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_CALL_NOT_IMPLEMENTED, ERROR_FILE_EXISTS,
        ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED,
    };

    match error.raw_os_error().map(|code| code as u32) {
        Some(ERROR_ALREADY_EXISTS | ERROR_FILE_EXISTS) => {
            io::Error::new(io::ErrorKind::AlreadyExists, error)
        }
        // Windows can report ACCESS_DENIED for an occupied directory. Only
        // classify it as a conflict if a non-following lookup proves occupancy.
        // A missing/inaccessible target must retain the actual permission error.
        Some(ERROR_ACCESS_DENIED) if std::fs::symlink_metadata(to).is_ok() => {
            io::Error::new(io::ErrorKind::AlreadyExists, error)
        }
        Some(ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED | ERROR_CALL_NOT_IMPLEMENTED) => {
            io::Error::new(io::ErrorKind::Unsupported, error)
        }
        _ => error,
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(super) fn publish(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "strict no-replace package publication is unsupported on this platform",
    ))
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
mod tests {
    use super::*;
    use std::{
        fs,
        path::PathBuf,
        sync::{Arc, Barrier},
        thread,
    };

    fn stage(parent: &Path, name: &str, contents: &str) -> PathBuf {
        let path = parent.join(name);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("plugin.wasm"), contents).unwrap();
        fs::write(path.join("plugin.toml"), contents).unwrap();
        path
    }

    fn assert_stage(path: &Path, contents: &str) {
        assert!(path.is_dir());
        assert_eq!(
            fs::read_to_string(path.join("plugin.wasm")).unwrap(),
            contents
        );
        assert_eq!(
            fs::read_to_string(path.join("plugin.toml")).unwrap(),
            contents
        );
        assert_eq!(fs::read_dir(path).unwrap().count(), 2);
    }

    fn assert_conflict(source: &Path, target: &Path) {
        let error = publish(source, target).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error:?}");
        assert_stage(source, "new");
    }

    #[test]
    fn publishes_complete_directory_to_fresh_unicode_path() {
        let root = tempfile::tempdir().unwrap();
        let source = stage(root.path(), "暂存", "new");
        let target = root.path().join("发布");

        publish(&source, &target).unwrap();

        assert!(!source.try_exists().unwrap());
        assert_stage(&target, "new");
    }

    #[test]
    fn rejects_existing_empty_directory() {
        let root = tempfile::tempdir().unwrap();
        let source = stage(root.path(), "source", "new");
        let target = root.path().join("target");
        fs::create_dir(&target).unwrap();

        assert_conflict(&source, &target);

        assert!(target.is_dir());
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    }

    #[test]
    fn rejects_existing_nonempty_directory() {
        let root = tempfile::tempdir().unwrap();
        let source = stage(root.path(), "source", "new");
        let target = stage(root.path(), "target", "old");
        fs::write(target.join("unrelated"), "keep").unwrap();

        assert_conflict(&source, &target);

        assert_eq!(
            fs::read_to_string(target.join("plugin.wasm")).unwrap(),
            "old"
        );
        assert_eq!(
            fs::read_to_string(target.join("plugin.toml")).unwrap(),
            "old"
        );
        assert_eq!(
            fs::read_to_string(target.join("unrelated")).unwrap(),
            "keep"
        );
        assert_eq!(fs::read_dir(&target).unwrap().count(), 3);
    }

    #[test]
    fn rejects_existing_file() {
        let root = tempfile::tempdir().unwrap();
        let source = stage(root.path(), "source", "new");
        let target = root.path().join("target");
        fs::write(&target, "old").unwrap();

        assert_conflict(&source, &target);

        assert!(fs::symlink_metadata(&target).unwrap().is_file());
        assert_eq!(fs::read_to_string(&target).unwrap(), "old");
    }

    #[cfg(unix)]
    fn directory_symlink(from: &Path, to: &Path) {
        std::os::unix::fs::symlink(from, to).unwrap();
    }

    #[cfg(windows)]
    fn directory_symlink(from: &Path, to: &Path) {
        std::os::windows::fs::symlink_dir(from, to)
            .expect("enable Windows Developer Mode or grant the symlink privilege");
    }

    #[test]
    #[cfg_attr(
        windows,
        ignore = "requires Windows Developer Mode or symlink privilege"
    )]
    fn rejects_existing_directory_symlink() {
        let root = tempfile::tempdir().unwrap();
        let source = stage(root.path(), "source", "new");
        let original = stage(root.path(), "original", "old");
        let target = root.path().join("target");
        directory_symlink(&original, &target);

        assert_conflict(&source, &target);

        assert!(
            fs::symlink_metadata(&target)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_link(&target).unwrap(), original);
        assert_stage(&original, "old");
    }

    #[test]
    #[cfg_attr(
        windows,
        ignore = "requires Windows Developer Mode or symlink privilege"
    )]
    fn rejects_existing_dangling_symlink() {
        let root = tempfile::tempdir().unwrap();
        let source = stage(root.path(), "source", "new");
        let missing = root.path().join("missing");
        let target = root.path().join("target");
        directory_symlink(&missing, &target);

        assert_conflict(&source, &target);

        assert!(
            fs::symlink_metadata(&target)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_link(&target).unwrap(), missing);
        assert!(!missing.try_exists().unwrap());
    }

    #[test]
    fn missing_destination_parent_preserves_source() {
        let root = tempfile::tempdir().unwrap();
        let source = stage(root.path(), "source", "new");
        let target = root.path().join("missing").join("target");

        let error = publish(&source, &target).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_stage(&source, "new");
        assert!(!target.try_exists().unwrap());
    }

    #[test]
    fn two_publishers_commit_exactly_one_complete_package() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        let barrier = Arc::new(Barrier::new(2));
        let publishers = ["first", "second"].map(|identity| {
            let source = stage(root.path(), identity, identity);
            let target = target.clone();
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                let result = publish(&source, &target);
                (source, identity, result)
            })
        });
        let results = publishers.map(|publisher| publisher.join().unwrap());

        assert_eq!(
            results
                .iter()
                .filter(|(_, _, result)| result.is_ok())
                .count(),
            1
        );
        for (source, identity, result) in results {
            match result {
                Ok(()) => {
                    assert!(!source.try_exists().unwrap());
                    assert_stage(&target, identity);
                }
                Err(error) => {
                    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error:?}");
                    assert_stage(&source, identity);
                }
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn unix_unsupported_errors_retain_os_causes() {
        use rustix::io::Errno;

        for errno in [Errno::NOSYS, Errno::NOTSUP, Errno::OPNOTSUPP] {
            let error = unix_error(errno);
            assert_eq!(error.kind(), io::ErrorKind::Unsupported);
            let cause = error
                .get_ref()
                .unwrap()
                .downcast_ref::<io::Error>()
                .unwrap();
            assert_eq!(cause.raw_os_error(), Some(errno.raw_os_error()));
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn unix_cross_device_and_invalid_input_errors_remain_original() {
        use rustix::io::Errno;

        for errno in [Errno::XDEV, Errno::INVAL, Errno::ACCESS] {
            let error = unix_error(errno);
            assert_eq!(error.raw_os_error(), Some(errno.raw_os_error()));
            assert_ne!(error.kind(), io::ErrorKind::Unsupported);
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_support_unicode_unc_and_verbatim_paths() {
        for (input, expected) in [
            (r"C:\包\发布", "\\\\?\\C:\\包\\发布\0"),
            (r"\\server\share\包", "\\\\?\\UNC\\server\\share\\包\0"),
            (r"\\?\C:\包\发布", "\\\\?\\C:\\包\\发布\0"),
            (
                r"\\?\UNC\server\share\包",
                "\\\\?\\UNC\\server\\share\\包\0",
            ),
        ] {
            assert_eq!(
                windows_path(Path::new(input)).unwrap(),
                expected.encode_utf16().collect::<Vec<_>>()
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_reject_nul_before_publication() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};

        let root = tempfile::tempdir().unwrap();
        let source = stage(root.path(), "source", "new");
        let invalid = PathBuf::from(OsString::from_wide(&[b'C' as u16, 0, b'x' as u16]));

        assert_eq!(
            publish(&source, &invalid).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_stage(&source, "new");
        assert_eq!(
            publish(&invalid, &root.path().join("target"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(!root.path().join("target").try_exists().unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn windows_error_mapping_preserves_permissions_and_cross_device_failures() {
        use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_NOT_SAME_DEVICE};

        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("missing");
        for code in [ERROR_ACCESS_DENIED, ERROR_NOT_SAME_DEVICE] {
            let error = windows_error(io::Error::from_raw_os_error(code as i32), &missing);
            assert_eq!(error.raw_os_error(), Some(code as i32));
        }
        let error = windows_error(
            io::Error::from_raw_os_error(ERROR_ACCESS_DENIED as i32),
            root.path(),
        );
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        let cause = error
            .get_ref()
            .unwrap()
            .downcast_ref::<io::Error>()
            .unwrap();
        assert_eq!(cause.raw_os_error(), Some(ERROR_ACCESS_DENIED as i32));
    }

    #[cfg(windows)]
    #[test]
    fn windows_unsupported_errors_retain_os_causes() {
        use windows_sys::Win32::Foundation::{
            ERROR_CALL_NOT_IMPLEMENTED, ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED,
        };

        for code in [
            ERROR_INVALID_FUNCTION,
            ERROR_NOT_SUPPORTED,
            ERROR_CALL_NOT_IMPLEMENTED,
        ] {
            let error = windows_error(
                io::Error::from_raw_os_error(code as i32),
                Path::new("unused"),
            );
            assert_eq!(error.kind(), io::ErrorKind::Unsupported);
            let cause = error
                .get_ref()
                .unwrap()
                .downcast_ref::<io::Error>()
                .unwrap();
            assert_eq!(cause.raw_os_error(), Some(code as i32));
        }
    }
}
