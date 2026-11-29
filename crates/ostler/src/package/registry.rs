//! Package provenance, explicit registration, and verified indexed preparation.

use std::path::{Path, PathBuf};

use super::{CollectionError, PackageId, PackageInfo, PackageRef, collection};
use crate::{
    ArtifactId, Kernel, ManagementError, Manifest,
    observation::ObservationContext,
    package,
    profiler::{ProfileOutcome, ProfilePhase},
};

/// Package identity is occupied only by directory admission, never by raw install.
pub(crate) struct PackageRegistration {
    info: PackageInfo,
    digest: [u8; 32],
    /// The bytes compiled for this artifact have been checked against their
    /// embedded declaration. Explicit registration does not require SDK metadata.
    verified: bool,
}

impl PackageRegistration {
    pub(crate) fn artifact(&self) -> ArtifactId {
        self.info.artifact()
    }

    fn info_for_source(&self, directory: PathBuf) -> PackageInfo {
        // Report the requested source without changing the primary source.
        PackageInfo {
            directory,
            directories: self.info.directories.clone(),
            manifest: self.info.manifest.clone(),
            artifact: self.info.artifact,
        }
    }
}

#[derive(Debug)]
pub struct PackageLoadFailure {
    pub directory: PathBuf,
    pub error: ManagementError,
}

/// Every path is attempted. Successes remain registered even if another fails.
#[derive(Debug, Default)]
#[must_use = "inspect failures before enabling plugins"]
pub struct PackageLoadReport {
    pub registered: Vec<PackageInfo>,
    pub reused: Vec<PackageInfo>,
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
            "{} registered, {} reused, {} failed",
            self.registered.len(),
            self.reused.len(),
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
        &self, directory: &Path,
    ) -> Result<PathBuf, ManagementError> {
        let absolute = std::path::absolute(directory).map_err(|source| ManagementError::Io {
            path: directory.to_owned(),
            source,
        })?;
        self.shared.policy().check_package(&absolute)?;
        Ok(absolute)
    }

    /// Directory registrations sorted by identity. Raw installs are not packages.
    pub fn packages(&self) -> Vec<PackageInfo> {
        self.shared
            .state()
            .packages
            .values()
            .map(|entry| entry.info.clone())
            .collect()
    }

    /// Look up an exact package identity without IO or guest execution.
    pub fn package(&self, identity: &PackageId) -> Option<PackageInfo> {
        self.shared
            .state()
            .packages
            .get(identity)
            .map(|entry| entry.info.clone())
    }

    /// All registered sources for an identity, in registration order.
    pub fn package_sources(&self, identity: &PackageId) -> Vec<PathBuf> {
        self.shared
            .state()
            .packages
            .get(identity)
            .map(|entry| entry.info.directories.clone())
            .unwrap_or_default()
    }

    /// Read a handwritten or SDK package, validate/compile, then register.
    ///
    /// This does not require embedded SDK metadata. Duplicate identities are
    /// refused before reading the component; raw installs occupy no identity.
    /// Files are snapshots and the two reads are not an atomic filesystem view.
    pub fn register(
        &mut self, directory: impl AsRef<Path>,
    ) -> Result<PackageInfo, ManagementError> {
        self.register_profiled(directory.as_ref(), &self.profile_context())
    }

    fn register_profiled(
        &mut self, directory: &Path, profile: &ObservationContext,
    ) -> Result<PackageInfo, ManagementError> {
        profile.observe(ProfilePhase::PackageLoad, |context| {
            let directory = self.authorize_package_directory(directory)?;
            let text = context.measure(ProfilePhase::ManifestRead, || {
                package::read_text(&directory.join(package::MANIFEST_FILE))
            })?;
            let manifest =
                context.measure(ProfilePhase::ManifestValidate, || Manifest::parse(&text))?;
            let identity = PackageId {
                id: manifest.id.clone(),
                version: manifest.version.clone(),
            };
            if self.shared.state().packages.contains_key(&identity) {
                return Err(ManagementError::DuplicatePackage(identity));
            }
            let bytes = context.measure(ProfilePhase::ComponentRead, || {
                package::read_bytes(
                    &directory.join(package::COMPONENT_FILE),
                    self.shared.limits.max_component_bytes,
                )
            })?;
            let digest = collection::digest(&bytes);
            let artifact = self.install_profiled(manifest.clone(), &bytes, context)?;
            let info = PackageInfo {
                directories: vec![directory.clone()],
                directory,
                manifest,
                artifact,
            };
            self.shared.state().packages.insert(
                identity,
                PackageRegistration {
                    info: info.clone(),
                    digest,
                    verified: false,
                },
            );
            Ok(info)
        })
    }

    /// Authorize this source, verify its content and compile only if necessary.
    /// Returns true only when a new compiled artifact was registered.
    pub(crate) fn prepare_package(
        &mut self, package: &PackageRef, profile: &ObservationContext,
    ) -> Result<(PackageInfo, bool), ManagementError> {
        let guard = profile.begin(ProfilePhase::PackageLoad);
        guard.name(&package.manifest().id);
        let context = guard.context();
        let result = guard.scope(|| {
            // Authorization is for this request, even when another source has
            // already supplied exactly the same verified compiled content.
            let directory = self.authorize_package_directory(package.directory())?;
            let identity = package.identity();
            let expected_digest = package.digest();
            let existing = {
                let state = self.shared.state();
                match state.packages.get(&identity) {
                    Some(entry) => {
                        let manifest_matches = entry.info.manifest == *package.manifest();
                        if expected_digest.is_some_and(|digest| {
                            entry.digest != *digest || !manifest_matches
                        }) {
                            return Err(ManagementError::PackageContentConflict {
                                package: identity,
                            });
                        }
                        let known_source = entry.info.directories.contains(&directory);
                        if expected_digest.is_some() && entry.verified && known_source {
                            return Ok((entry.info_for_source(directory), false));
                        }
                        Some((entry.digest, manifest_matches, entry.verified, known_source))
                    }
                    None => None,
                }
            };
            // A directory snapshot without an expected digest must always read
            // and verify the component before it can reuse a registration.
            let path = directory.join(package::COMPONENT_FILE);
            let bytes = context.measure(ProfilePhase::ComponentRead, || {
                package::read_bytes(&path, self.shared.limits.max_component_bytes)
            })?;
            let digest = collection::digest(&bytes);
            if expected_digest.is_some_and(|expected| *expected != digest) {
                return Err(CollectionError::DigestMismatch(path).into());
            }
            // Matching bytes and declarations inherit the artifact's previous
            // embedded-manifest check, but an explicit registration has none.
            if expected_digest.is_none() || !matches!(existing, Some((_, _, true, _))) {
                context.measure(ProfilePhase::ManifestValidate, || {
                    collection::validate_embedded(package.manifest(), &bytes, &path)
                })?;
            }
            if let Some((registered_digest, manifest_matches, _, known_source)) = existing {
                if registered_digest != digest || !manifest_matches {
                    return Err(ManagementError::PackageContentConflict { package: identity });
                }
                let mut state = self.shared.state();
                let entry = state
                    .packages
                    .get_mut(&identity)
                    .expect("registered identity");
                entry.verified = true;
                if !known_source {
                    entry.info.directories.push(directory.clone());
                }
                return Ok((entry.info_for_source(directory), false));
            }
            let artifact = self.install_profiled(package.manifest().clone(), &bytes, &context)?;
            let info = PackageInfo {
                directories: vec![directory.clone()],
                directory,
                manifest: package.manifest().clone(),
                artifact,
            };
            self.shared.state().packages.insert(
                identity,
                PackageRegistration {
                    info: info.clone(),
                    digest,
                    verified: true,
                },
            );
            Ok((info, true))
        });
        if let Ok((info, _)) = &result {
            guard.artifact(info.artifact());
        }
        if matches!(&result, Ok((_, false))) {
            guard.finish(ProfileOutcome::Reused);
        } else {
            guard.finish_result(&result);
        }
        result
    }

    /// Attempt every directory independently, never starting guest instances.
    pub fn load_packages(
        &mut self, directories: impl IntoIterator<Item = impl AsRef<Path>>,
    ) -> PackageLoadReport {
        let mut report = PackageLoadReport::default();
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
}
