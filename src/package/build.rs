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
    #[error("package IO failed at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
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
    /// Validate an SDK core module and write `plugin.wasm` and `plugin.toml` into
    /// exactly `directory`. Names are fixed by the loader, not caller options.
    ///
    /// Metadata, encoding and size errors occur before creating/writing output.
    /// Existing files with these names are overwritten; unrelated files are left
    /// alone. The two writes are not an atomic publish: IO errors can leave partial
    /// output. Finish packaging before registering or distributing the directory.
    pub fn package(
        &self, input: impl AsRef<Path>, directory: impl AsRef<Path>,
    ) -> Result<PackagedPlugin, PackagingError> {
        let guard = StageGuard::trace("package");
        let result = guard.scope(|| {
            let input = input.as_ref();
            let directory = directory.as_ref();
            let module = fs::read(input).map_err(|source| io_error(input, source))?;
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

            fs::create_dir_all(directory).map_err(|source| io_error(directory, source))?;
            let component_path = directory.join(COMPONENT_FILE);
            fs::write(&component_path, component)
                .map_err(|source| io_error(&component_path, source))?;
            let manifest_path = directory.join(MANIFEST_FILE);
            fs::write(&manifest_path, text).map_err(|source| io_error(&manifest_path, source))?;
            Ok(PackagedPlugin {
                directory: directory.to_owned(),
                manifest,
            })
        });
        guard.finish_result(&result);
        result
    }
}

fn io_error(path: &Path, source: std::io::Error) -> PackagingError {
    PackagingError::Io {
        path: path.to_owned(),
        source,
    }
}
