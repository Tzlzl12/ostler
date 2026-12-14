use std::{io, path::Path};

#[cfg(any(unix, windows))]
use std::{fs, io::Write};
#[cfg(any(unix, windows))]
use tempfile::{Builder, TempPath};

#[derive(Debug, thiserror::Error)]
pub enum PublishError {
    #[error("component destination already exists")]
    AlreadyExists,
    /// The atomic primitive is unavailable here. On Linux, EPERM can mean
    /// either a filesystem without hard links or a policy forbidding them.
    #[error("atomic no-replace component publication is unavailable")]
    Unsupported,
    #[error("component was not published: {0}")]
    NotPublished(#[source] io::Error),
    #[error("component was published, but temporary file cleanup failed: {0}")]
    PublishedCleanupFailed(#[source] io::Error),
    #[error("component publication outcome is unknown: {0}")]
    OutcomeUnknown(#[source] io::Error),
}

/// Publish complete bytes at a new destination in one atomic operation.
///
/// The caller supplies a trusted path with a stable parent directory and a
/// filesystem that implements atomic hard links and reliably reports their
/// outcomes. The staging entry must remain under this function's control until
/// cleanup. This operation does not synchronize the file or directory to disk.
pub fn publish_component(path: impl AsRef<Path>, bytes: &[u8]) -> Result<(), PublishError> {
    #[cfg(any(unix, windows))]
    {
        publish_with(
            path.as_ref(),
            bytes,
            |from, to| fs::hard_link(from, to),
            TempPath::close,
        )
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, bytes);
        Err(PublishError::Unsupported)
    }
}

#[cfg(any(unix, windows))]
fn publish_with(
    path: &Path, bytes: &[u8], link: impl FnOnce(&Path, &Path) -> io::Result<()>,
    cleanup: impl FnOnce(TempPath) -> io::Result<()>,
) -> Result<(), PublishError> {
    let invalid_destination = || {
        PublishError::NotPublished(io::Error::new(
            io::ErrorKind::InvalidInput,
            "component destination must have a file name",
        ))
    };
    path.file_name().ok_or_else(invalid_destination)?;

    // Pin the base for relative paths before resolving the staging name.
    // On Unix preserve trailing separators and dot components for the syscall.
    #[cfg(unix)]
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(PublishError::NotPublished)?
            .join(path)
    };
    #[cfg(windows)]
    let path = std::path::absolute(path).map_err(PublishError::NotPublished)?;

    let destination_name = path.file_name().ok_or_else(invalid_destination)?;
    let parent = path.parent().ok_or_else(invalid_destination)?;
    // Windows can reject directory destinations with AccessDenied. Detect a
    // visible occupied name before attempting the link, which still rejects
    // names created by concurrent publishers.
    #[cfg(windows)]
    if fs::symlink_metadata(&path).is_ok() {
        return Err(PublishError::AlreadyExists);
    }

    // A random name alone could equal the requested destination. Distinct
    // leading digits stay distinct even under case folding and DOS aliases.
    let staging_prefix = if destination_name.as_encoded_bytes().starts_with(b"0") {
        "1-ostler-"
    } else {
        "0-ostler-"
    };
    let mut builder = Builder::new();
    builder.prefix(staging_prefix);
    #[cfg(unix)]
    let staging = builder.tempfile_in(parent);
    // A Windows hard link would retain tempfile's FILE_ATTRIBUTE_TEMPORARY.
    // Let the builder manage the name and cleanup of an ordinary new file.
    #[cfg(windows)]
    let staging = builder.make_in(parent, |name| fs::File::create_new(name));
    let mut staging = staging.map_err(PublishError::NotPublished)?;
    staging
        .write_all(bytes)
        .map_err(PublishError::NotPublished)?;
    let staging = staging.into_temp_path();

    // The link creates the only destination entry this function can change.
    // Cleanup only removes the staging name, including when commit is unknown.
    link(&staging, &path).map_err(classify_link_error)?;
    cleanup(staging).map_err(PublishError::PublishedCleanupFailed)
}

#[cfg(any(unix, windows))]
fn classify_link_error(error: io::Error) -> PublishError {
    use io::ErrorKind;

    #[cfg(windows)]
    {
        // CreateHardLinkW can report these without an Unsupported ErrorKind.
        const ERROR_INVALID_FUNCTION: i32 = 1;
        const ERROR_NOT_SUPPORTED: i32 = 50;
        if matches!(
            error.raw_os_error(),
            Some(ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED)
        ) {
            return PublishError::Unsupported;
        }
    }

    #[cfg(target_os = "linux")]
    if error.raw_os_error() == Some(rustix::io::Errno::PERM.raw_os_error()) {
        return PublishError::Unsupported;
    }

    match error.kind() {
        ErrorKind::AlreadyExists => PublishError::AlreadyExists,
        ErrorKind::Unsupported => PublishError::Unsupported,
        ErrorKind::NotFound
        | ErrorKind::PermissionDenied
        | ErrorKind::NotADirectory
        | ErrorKind::IsADirectory
        | ErrorKind::DirectoryNotEmpty
        | ErrorKind::ReadOnlyFilesystem
        | ErrorKind::InvalidInput
        | ErrorKind::InvalidFilename
        | ErrorKind::StorageFull
        | ErrorKind::QuotaExceeded
        | ErrorKind::CrossesDevices
        | ErrorKind::TooManyLinks
        | ErrorKind::OutOfMemory => PublishError::NotPublished(error),
        _ => PublishError::OutcomeUnknown(error),
    }
}

#[cfg(all(test, any(unix, windows)))]
mod tests;
