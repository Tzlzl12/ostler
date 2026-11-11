//! Artifact identity, synchronous registration, and declaration queries.

use std::path::PathBuf;

use wasmtime::component::Component;

use super::Kernel;
use crate::{
    Error, Manifest, Result,
    component::Guest,
    profiler::{ProfileContext, ProfilePhase},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ArtifactId {
    kernel: u64,
    serial: u64,
}

#[derive(Clone)]
pub(crate) struct Artifact {
    pub(crate) manifest: Manifest,
    pub(super) component: Component,
    // Only explicit directory registration occupies a package identity.
    pub(crate) directory: Option<PathBuf>,
}

impl Kernel {
    /// Validate and compile bytes, without executing the component. This is a
    /// synchronous admission boundary; compilation is not covered by guest fuel.
    pub fn install(&mut self, manifest: Manifest, bytes: &[u8]) -> Result<ArtifactId> {
        self.install_with_directory(manifest, bytes, None, &self.shared.profile.clone())
    }

    pub(crate) fn install_with_directory(
        &mut self, manifest: Manifest, bytes: &[u8], directory: Option<PathBuf>,
        profile: &ProfileContext,
    ) -> Result<ArtifactId> {
        let guard = profile.begin(ProfilePhase::Install);
        guard.name(&manifest.id);
        let context = guard.context();
        let result = (|| {
            context.measure(ProfilePhase::ManifestValidate, || manifest.validate())?;
            self.shared
                .check_size(bytes.len(), self.shared.limits.max_component_bytes)?;
            if self.shared.state().artifacts.len() >= self.shared.limits.max_artifacts {
                return Err(Error::ResourceLimit("artifacts".into()));
            }
            let component = context.measure(ProfilePhase::Compile, || {
                Component::new(&self.shared.engine, bytes).map_err(|e| Error::Abi(e.to_string()))
            })?;
            context.measure(ProfilePhase::AbiValidate, || {
                Guest::validate(&self.shared.engine, &component)
            })?;
            let mut state = self.shared.state();
            let id = ArtifactId {
                kernel: state.kernel,
                serial: state.next()?,
            };
            state.artifacts.insert(
                id,
                Artifact {
                    manifest,
                    component,
                    directory,
                },
            );
            Ok(id)
        })();
        if let Ok(id) = &result {
            guard.artifact(*id);
        }
        guard.finish_result(&result);
        result
    }

    /// Inspect the authoritative declaration without running or changing a component.
    pub fn artifact_manifest(&self, artifact: ArtifactId) -> Result<Manifest> {
        self.shared
            .state()
            .artifacts
            .get(&artifact)
            .map(|artifact| artifact.manifest.clone())
            .ok_or(Error::UnknownArtifact)
    }
}
