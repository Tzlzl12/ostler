//! Artifact identity, synchronous registration, and declaration queries.

use wasmtime::component::Component;

use super::{Kernel, state::{InstanceOrigin, Phase}};
use crate::{
    Error, Manifest, Result, component::Guest, observation::ObservationContext,
    profiler::ProfilePhase,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ArtifactId {
    pub(super) kernel: u64,
    pub(super) serial: u64,
}

pub(crate) struct Artifact {
    pub(crate) manifest: Manifest,
    pub(super) component: Component,
}

impl Kernel {
    /// Validate and compile bytes, without executing the component. This is a
    /// synchronous admission boundary; compilation is not covered by guest fuel.
    pub fn install(&mut self, manifest: Manifest, bytes: &[u8]) -> Result<ArtifactId> {
        self.install_profiled(manifest, bytes, &self.profile_context())
    }

    pub(crate) fn install_profiled(
        &mut self, manifest: Manifest, bytes: &[u8], profile: &ObservationContext,
    ) -> Result<ArtifactId> {
        let guard = profile.begin(ProfilePhase::Install);
        guard.name(&manifest.id);
        let context = guard.context();
        let result = guard.scope(|| {
            context.measure(ProfilePhase::ManifestValidate, || manifest.validate())?;
            self.shared
                .check_size(bytes.len(), self.shared.limits.max_component_bytes)?;
            if self.shared.state().artifacts.len() >= self.shared.limits.max_artifacts {
                return Err(Error::ResourceLimit("artifacts".into()));
            }
            let component = context.measure(ProfilePhase::Compile, || {
                Component::new(&self.shared.engine, bytes)
                    .map_err(|e| Error::ComponentCompile(e.to_string()))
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
                },
            );
            Ok(id)
        });
        if let Ok(id) = &result {
            guard.artifact(*id);
        }
        guard.finish_result(&result);
        result
    }

    /// Remove a compiled artifact and its package registration, releasing one slot.
    ///
    /// Non-ended instances prevent removal. Plans and queued activations do not
    /// reserve the artifact; an activation that later looks up this ID fails.
    /// Files and ended instance history are not affected.
    pub fn unload_artifact(&mut self, artifact: ArtifactId) -> Result<()> {
        let removed = {
            let mut state = self.shared.state();
            if !state.artifacts.contains_key(&artifact) {
                return Err(Error::UnknownArtifact);
            }
            let instances: Vec<_> = state
                .instances
                .iter()
                .filter_map(|(&id, entry)| {
                    (entry.origin == InstanceOrigin::Wasm(artifact) && entry.phase != Phase::Ended)
                        .then_some(id)
                })
                .collect();
            if !instances.is_empty() {
                return Err(Error::ArtifactInUse { artifact, instances });
            }
            state
                .packages
                .retain(|_, registration| registration.artifact() != artifact);
            state.artifacts.remove(&artifact).expect("checked artifact")
        };
        // Drop the compiled component outside the state lock.
        drop(removed);
        Ok(())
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
