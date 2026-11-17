//! Directory IO and immutable registered-package descriptions.

use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::{ArtifactId, ManagementError, Manifest, observation::StageGuard};

#[cfg(feature = "packaging")]
mod build;
mod collection;
#[cfg(feature = "packaging")]
mod publish;
mod registry;

#[cfg(feature = "packaging")]
pub use build::{PackagedPlugin, PackagingError, PluginPackager};
pub use collection::{
    CollectionError, CollectionLimits, PackageRef, PluginCollection, build_collection_index,
};
pub(crate) use registry::PackageRegistration;
pub use registry::{PackageLoadFailure, PackageLoadReport};

pub(crate) const MAX_TEXT_BYTES: usize = 64 * 1024;
pub(crate) const MANIFEST_FILE: &str = "plugin.toml";
pub(crate) const COMPONENT_FILE: &str = "plugin.wasm";

/// A plugin artifact identity, not an instance name or a business capability.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PackageId {
    pub id: String,
    pub version: Version,
}

/// An immutable snapshot. The path records provenance, not a live file binding.
#[derive(Clone, Debug)]
pub struct PackageInfo {
    pub(super) directory: PathBuf,
    pub(super) directories: Vec<PathBuf>,
    pub(super) manifest: Manifest,
    pub(super) artifact: ArtifactId,
}

impl PackageInfo {
    pub fn identity(&self) -> PackageId {
        PackageId {
            id: self.manifest.id.clone(),
            version: self.manifest.version.clone(),
        }
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn artifact(&self) -> ArtifactId {
        self.artifact
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// Every successfully registered source, in registration order.
    pub fn directories(&self) -> &[PathBuf] {
        &self.directories
    }
}

/// Read a directory package's declaration without compiling or executing its component.
///
/// Uses the same fixed manifest name, regular-file checks, text bound and parser
/// as directory registration. It does not read `plugin.wasm`, check its ABI or
/// prove that the package is loadable. Paths must be trusted and stable; symlinks
/// follow operating-system rules, as they do during registration.
pub fn read_package_manifest(directory: impl AsRef<Path>) -> Result<Manifest, ManagementError> {
    let guard = StageGuard::trace("package_manifest_read");
    let result = guard.scope(|| {
        let text = read_text(&directory.as_ref().join(MANIFEST_FILE))?;
        Ok(Manifest::parse(&text)?)
    });
    guard.finish_result(&result);
    result
}

pub(super) fn read_text(path: &Path) -> Result<String, ManagementError> {
    String::from_utf8(read_bytes(path, MAX_TEXT_BYTES)?).map_err(|source| ManagementError::Utf8 {
        path: path.to_owned(),
        source,
    })
}

pub(super) fn read_bytes(path: &Path, limit: usize) -> Result<Vec<u8>, ManagementError> {
    let io_error = |source| ManagementError::Io {
        path: path.to_owned(),
        source,
    };
    // Reject special files before opening them (notably a FIFO). This is not a
    // race-proof filesystem sandbox: the host must supply stable local paths.
    if !fs::metadata(path).map_err(io_error)?.is_file() {
        return Err(ManagementError::NotRegularFile(path.to_owned()));
    }
    let file = File::open(path).map_err(io_error)?;
    if !file.metadata().map_err(io_error)?.is_file() {
        return Err(ManagementError::NotRegularFile(path.to_owned()));
    }
    let mut bytes = Vec::new();
    file.take((limit as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() > limit {
        return Err(ManagementError::TooLarge {
            path: path.to_owned(),
            limit,
            actual: bytes.len(),
        });
    }
    Ok(bytes)
}
