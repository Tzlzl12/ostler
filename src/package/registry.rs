//! Directory-package registration and immutable views of installed artifacts.

use std::path::{Path, PathBuf};

use super::{PackageId, PackageInfo};
use crate::{
    Kernel, ManagementError, Manifest, package,
    profiler::{ProfileContext, ProfileOutcome, ProfilePhase},
};

#[derive(Debug)]
pub struct PackageLoadFailure {
    pub directory: PathBuf,
    pub error: ManagementError,
}

/// Every path is attempted. Successes remain registered even if another fails.
#[derive(Debug)]
#[must_use = "inspect failures before enabling plugins"]
pub struct PackageLoadReport {
    pub registered: Vec<PackageInfo>,
    pub failures: Vec<PackageLoadFailure>,
}

impl PackageLoadReport {
    pub fn is_success(&self) -> bool {
        self.failures.is_empty()
    }
}

impl std::fmt::Display for PackageLoadReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} registered, {} failed",
            self.registered.len(),
            self.failures.len(),
        )?;
        for failure in &self.failures {
            write!(f, "; {}: {}", failure.directory.display(), failure.error)?;
        }
        Ok(())
    }
}

impl Kernel {
    pub(crate) fn authorize_package_directory(
        &self, directory: &std::path::Path,
    ) -> std::result::Result<PathBuf, ManagementError> {
        let absolute = std::path::absolute(directory).map_err(|source| ManagementError::Io {
            path: directory.to_owned(),
            source,
        })?;
        self.shared.policy().check_package(&absolute)?;
        Ok(absolute)
    }

    /// Directory registrations, sorted by package identity, not running instances.
    /// Raw byte installations do not appear in this view.
    pub fn packages(&self) -> Vec<PackageInfo> {
        let mut packages: Vec<_> = self
            .shared
            .state()
            .artifacts
            .iter()
            .filter_map(|(id, artifact)| {
                Some(PackageInfo {
                    directory: artifact.directory.clone()?,
                    manifest: artifact.manifest.clone(),
                    artifact: *id,
                })
            })
            .collect();
        packages.sort_by_cached_key(PackageInfo::identity);
        packages
    }

    /// Look up an exact directory-package identity without IO or guest execution.
    pub fn package(&self, identity: &PackageId) -> Option<PackageInfo> {
        self.shared
            .state()
            .artifacts
            .iter()
            .find_map(|(id, artifact)| {
                if artifact.manifest.id != identity.id
                    || artifact.manifest.version != identity.version
                {
                    return None;
                }
                Some(PackageInfo {
                    directory: artifact.directory.clone()?,
                    manifest: artifact.manifest.clone(),
                    artifact: *id,
                })
            })
    }

    /// Read `plugin.toml` and `plugin.wasm`, validate/compile, then register.
    ///
    /// This is synchronous IO/compilation and does not instantiate guest code.
    /// Identical directory-package identities are refused before reading/compiling
    /// the component. Raw `install` artifacts do not occupy these identities.
    /// Files are snapshots, with no atomicity across the two filesystem reads.
    pub fn register(
        &mut self, directory: impl AsRef<Path>,
    ) -> Result<PackageInfo, ManagementError> {
        self.register_profiled(directory.as_ref(), &self.shared.profile.clone())
    }

    fn register_profiled(
        &mut self, directory: &Path, profile: &ProfileContext,
    ) -> Result<PackageInfo, ManagementError> {
        profile.observe(ProfilePhase::PackageLoad, |context| {
            let directory = self.authorize_package_directory(directory.as_ref())?;
            let text = context.measure(ProfilePhase::ManifestRead, || {
                package::read_text(&directory.join(package::MANIFEST_FILE))
            })?;
            let manifest =
                context.measure(ProfilePhase::ManifestValidate, || Manifest::parse(&text))?;
            let identity = PackageId {
                id: manifest.id.clone(),
                version: manifest.version.clone(),
            };
            if self.package(&identity).is_some() {
                return Err(ManagementError::DuplicatePackage(identity));
            }
            let bytes = context.measure(ProfilePhase::ComponentRead, || {
                package::read_bytes(
                    &directory.join(package::COMPONENT_FILE),
                    self.shared.limits.max_component_bytes,
                )
            })?;
            let artifact = self.install_with_directory(
                manifest.clone(),
                &bytes,
                Some(directory.clone()),
                context,
            )?;
            Ok(PackageInfo {
                directory,
                manifest,
                artifact,
            })
        })
    }

    /// Attempt every directory independently, retaining successes and failures.
    ///
    /// This operation has no activation preconditions and never starts instances.
    /// It performs synchronous IO/compilation, not an atomic transaction; no files
    /// are written. Inspect the report before deciding whether to enable anything.
    pub fn load_packages(
        &mut self, directories: impl IntoIterator<Item = impl AsRef<Path>>,
    ) -> PackageLoadReport {
        let mut report = PackageLoadReport {
            registered: Vec::new(),
            failures: Vec::new(),
        };
        for directory in directories {
            let directory = directory.as_ref();
            match self.register(directory) {
                Ok(info) => report.registered.push(info),
                Err(error) => report.failures.push(PackageLoadFailure {
                    directory: directory.to_owned(),
                    error,
                }),
            }
        }
        report
    }

    pub(crate) fn load_configuration_packages(
        &mut self, directories: &[PathBuf], profile: &ProfileContext,
    ) -> PackageLoadReport {
        let mut report = PackageLoadReport {
            registered: Vec::new(),
            failures: Vec::new(),
        };
        for directory in directories {
            let result = (|| {
                let absolute = self.authorize_package_directory(directory)?;
                let registered = self
                    .shared
                    .state()
                    .artifacts
                    .iter()
                    .find_map(|(id, artifact)| {
                        (artifact.directory.as_ref() == Some(&absolute)).then(|| PackageInfo {
                            directory: absolute.clone(),
                            manifest: artifact.manifest.clone(),
                            artifact: *id,
                        })
                    });
                match registered {
                    Some(registered) => {
                        let reused = profile.begin(ProfilePhase::PackageLoad);
                        reused.artifact(registered.artifact);
                        reused.finish(ProfileOutcome::Reused);
                        Ok(registered)
                    }
                    None => self.register_profiled(&absolute, profile),
                }
            })();
            match result {
                Ok(package) => report.registered.push(package),
                Err(error) => report.failures.push(PackageLoadFailure {
                    directory: directory.clone(),
                    error,
                }),
            }
        }
        report
    }
}
