//! Host-side build tooling, independent of a live Kernel or application CLI.

use std::{
    fs,
    path::{Path, PathBuf},
};

use super::{COMPONENT_FILE, MANIFEST_FILE, MAX_TEXT_BYTES};
use crate::{Error, Limits, Manifest, observation::StageGuard};

/// Failures while validating or writing a directory package.
#[derive(Debug, thiserror::Error)]
pub enum PackagingError {
    #[error("package IO failed while {operation} at {path}: {source}")]
    Io {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("package destination already exists at {path}: {source}")]
    TargetExists {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("strict package publication is unsupported at {path}: {source}")]
    PublicationUnsupported {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot publish package from {staging} to {path}: {source}")]
    Publication {
        path: PathBuf,
        staging: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The original failure remains the error source; cleanup is secondary.
    #[error("{error}; also failed to remove temporary package at {staging}: {cleanup}")]
    Cleanup {
        #[source]
        error: Box<PackagingError>,
        staging: PathBuf,
        cleanup: std::io::Error,
    },
    #[error(transparent)]
    Metadata(#[from] Error),
    #[error("cannot encode component: {0}")]
    Component(String),
    #[error("cannot serialize plugin manifest: {0}")]
    ManifestSerialization(#[from] toml::ser::Error),
    #[error("generated manifest exceeds {MAX_TEXT_BYTES} bytes ({actual})")]
    ManifestTooLarge { actual: usize },
    #[error("generated component exceeds {limit} bytes ({actual})")]
    ComponentTooLarge { limit: usize, actual: usize },
}

/// A written directory package, not a registration or a running plugin.
#[derive(Clone, Debug)]
pub struct PackagedPlugin {
    directory: PathBuf,
    manifest: Manifest,
}

impl PackagedPlugin {
    /// Pass this directory directly to `Kernel::register`.
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }
}

/// Package an SDK core Wasm module for the Kernel's directory-loading contract.
///
/// Available with the `packaging` feature. Applications can expose this API through
/// their own CLI, build integration or UI; plugin authors need no kernel CLI.
/// No guest code executes and no Kernel is created. Input and output locations
/// must be trusted, stable local paths. This does not invoke Cargo or install a
/// plugin, and component encoding does not replace runtime ABI/authorization checks.
#[derive(Clone, Debug)]
pub struct PluginPackager {
    /// Maximum encoded component size, defaulting to `Limits::default()`.
    /// Set this to the intended Kernel's `max_component_bytes` when it differs.
    /// This bounds the output, not input reads or encoder CPU/memory allocation.
    pub max_component_bytes: usize,
}

impl Default for PluginPackager {
    fn default() -> Self {
        Self {
            max_component_bytes: Limits::default().max_component_bytes,
        }
    }
}

impl PluginPackager {
    /// Validate an SDK core module and publish `plugin.wasm` and `plugin.toml`
    /// into exactly `directory`, which must not exist (even as an empty directory
    /// or dangling symlink). Fixed names are part of the loader's package format.
    ///
    /// Metadata, encoding and size errors precede output creation. A complete
    /// sibling temporary directory is committed with a strict no-replace rename;
    /// competing publishers cannot overwrite the winner. Unsupported platforms
    /// or filesystems fail rather than falling back to copying or replacement.
    ///
    /// On failure, only this operation's temporary directory is cleaned up;
    /// cleanup errors retain the original error and residual path. Newly created
    /// parents may remain. New directories/files follow normal permissions and
    /// umask or inherited ACLs. A crash may leave temporary output, or a complete
    /// published package if the commit happened before the crash.
    ///
    /// Requires trusted, stable local parent paths. This is not a sandbox,
    /// power-loss durability, collection-index switch, or running-plugin update.
    pub fn package(
        &self, input: impl AsRef<Path>, directory: impl AsRef<Path>,
    ) -> Result<PackagedPlugin, PackagingError> {
        let guard = StageGuard::trace("package");
        let result = guard.scope(|| {
            let input = input.as_ref();
            let directory = directory.as_ref();
            reject_existing(directory)?;
            let module =
                fs::read(input).map_err(|source| io_error("reading input", input, source))?;
            let manifest = Manifest::from_wasm(&module)?;
            guard.name(&manifest.id);
            let component = wit_component::ComponentEncoder::default()
                .module(&module)
                .and_then(|encoder| encoder.validate(true).encode())
                .map_err(|error| PackagingError::Component(error.to_string()))?;
            if Manifest::from_wasm(&component)? != manifest {
                return Err(PackagingError::Metadata(Error::InvalidManifest(
                    "component encoding changed the embedded contract".into(),
                )));
            }
            if component.len() > self.max_component_bytes {
                return Err(PackagingError::ComponentTooLarge {
                    limit: self.max_component_bytes,
                    actual: component.len(),
                });
            }
            let text = toml::to_string(&manifest)?;
            if text.len() > MAX_TEXT_BYTES {
                return Err(PackagingError::ManifestTooLarge { actual: text.len() });
            }

            let parent = directory
                .parent()
                .filter(|path| !path.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            fs::create_dir_all(parent)
                .map_err(|source| io_error("creating parent directory", parent, source))?;
            // tempfile's default directory mode uses DirBuilder, so umask / ACL
            // inheritance matches a normal new package without a later chmod.
            let staging = tempfile::Builder::new()
                .prefix(".ostler-package-")
                .tempdir_in(parent)
                .map_err(|source| io_error("creating temporary package", parent, source))?;
            publish_staged(staging, directory, &component, &text)?;
            Ok(PackagedPlugin {
                directory: directory.to_owned(),
                manifest,
            })
        });
        guard.finish_result(&result);
        result
    }
}

fn reject_existing(path: &Path) -> Result<(), PackagingError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(PackagingError::TargetExists {
            path: path.to_owned(),
            source: std::io::ErrorKind::AlreadyExists.into(),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(io_error("checking destination", path, source)),
    }
}

fn publish_staged(
    mut staging: tempfile::TempDir, directory: &Path, component: &[u8], text: &str,
) -> Result<(), PackagingError> {
    let result = (|| {
        let component_path = staging.path().join(COMPONENT_FILE);
        fs::write(&component_path, component)
            .map_err(|source| io_error("writing component", &component_path, source))?;
        let manifest_path = staging.path().join(MANIFEST_FILE);
        fs::write(&manifest_path, text)
            .map_err(|source| io_error("writing manifest", &manifest_path, source))?;
        super::publish::publish(staging.path(), directory).map_err(|source| match source.kind() {
            std::io::ErrorKind::AlreadyExists => PackagingError::TargetExists {
                path: directory.to_owned(),
                source,
            },
            std::io::ErrorKind::Unsupported => PackagingError::PublicationUnsupported {
                path: directory.to_owned(),
                source,
            },
            _ => PackagingError::Publication {
                path: directory.to_owned(),
                staging: staging.path().to_owned(),
                source,
            },
        })
    })();
    match result {
        Ok(()) => {
            // The entire directory has moved; there is no successful-path
            // cleanup or fallible follow-up that could misreport the commit.
            staging.disable_cleanup(true);
            Ok(())
        }
        Err(error) => Err(cleanup_failed(staging, error)),
    }
}

fn cleanup_failed(staging: tempfile::TempDir, error: PackagingError) -> PackagingError {
    let path = staging.keep();
    match fs::remove_dir_all(&path) {
        Ok(()) => error,
        Err(cleanup) => PackagingError::Cleanup {
            error: Box::new(error),
            staging: path,
            cleanup,
        },
    }
}

fn io_error(operation: &'static str, path: &Path, source: std::io::Error) -> PackagingError {
    PackagingError::Io {
        operation,
        path: path.to_owned(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    #[test]
    fn second_write_failure_removes_staged_component_without_publishing() {
        let root = tempfile::tempdir().unwrap();
        let staging = tempfile::tempdir_in(root.path()).unwrap();
        let staged_path = staging.path().to_owned();
        fs::create_dir(staging.path().join(MANIFEST_FILE)).unwrap();
        let destination = root.path().join("package");
        let error = publish_staged(staging, &destination, b"component", "manifest").unwrap_err();
        assert!(matches!(
            error,
            PackagingError::Io { path, .. } if path == staged_path.join(MANIFEST_FILE)
        ));
        assert!(!staged_path.exists());
        assert!(!destination.exists());
    }

    #[test]
    fn target_created_after_preflight_is_not_replaced() {
        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("package");
        reject_existing(&destination).unwrap();
        let staging = tempfile::tempdir_in(root.path()).unwrap();
        let staged_path = staging.path().to_owned();
        fs::create_dir(&destination).unwrap();
        let error = publish_staged(staging, &destination, b"component", "manifest").unwrap_err();
        assert!(matches!(
            error,
            PackagingError::TargetExists { path, source }
                if path == destination && source.kind() == ErrorKind::AlreadyExists
        ));
        assert!(destination.is_dir());
        assert!(fs::read_dir(&destination).unwrap().next().is_none());
        assert!(!staged_path.exists());
    }

    #[test]
    fn publication_io_failure_keeps_context_and_cleans_the_stage() {
        let root = tempfile::tempdir().unwrap();
        let staging = tempfile::tempdir_in(root.path()).unwrap();
        let staged_path = staging.path().to_owned();
        let destination = root.path().join("missing/package");
        let error = publish_staged(staging, &destination, b"component", "manifest").unwrap_err();
        assert!(matches!(
            error,
            PackagingError::Publication { path, staging, source }
                if path == destination && staging == staged_path
                    && source.kind() == ErrorKind::NotFound
        ));
        assert!(!destination.exists());
        assert!(!staged_path.exists());
    }

    #[test]
    fn cleanup_failure_retains_original_error_and_residual_location() {
        let root = tempfile::tempdir().unwrap();
        let staging = tempfile::tempdir_in(root.path()).unwrap();
        let path = staging.path().to_owned();
        // Force a deterministic remove_dir_all error without permission or
        // disk-space assumptions; only the test's own temporary path is changed.
        fs::remove_dir(&path).unwrap();
        fs::write(&path, b"residual").unwrap();
        let original_path = root.path().join("input");
        let original = io_error(
            "reading input",
            &original_path,
            ErrorKind::UnexpectedEof.into(),
        );
        let error = cleanup_failed(staging, original);
        let PackagingError::Cleanup {
            error,
            staging,
            cleanup,
        } = error
        else {
            panic!("cleanup failure lost");
        };
        assert_eq!(staging, path);
        assert!(matches!(
            *error,
            PackagingError::Io { path, source, .. }
                if path == original_path && source.kind() == ErrorKind::UnexpectedEof
        ));
        assert_ne!(cleanup.kind(), ErrorKind::UnexpectedEof);
        assert_eq!(fs::read(path).unwrap(), b"residual");
    }
}
