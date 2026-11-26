//! Artifact identity, synchronous registration, and declaration queries.

use wasmtime::{Engine, component::Component};

use super::{
    Kernel,
    state::{InstanceOrigin, Phase, Shared},
};
use crate::{
    Error, Manifest, Result,
    component::Guest,
    observation::ObservationContext,
    profiler::{ProfileContext, ProfilePhase},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ArtifactId {
    pub(super) kernel: u64,
    pub(super) serial: u64,
}

#[derive(Debug)]
pub(crate) struct Artifact {
    pub(crate) manifest: Manifest,
    pub(super) component: Component,
}

/// A synchronous compiler that can be moved to a caller-owned worker thread.
#[derive(Clone, Debug)]
pub struct ArtifactCompiler {
    kernel: u64,
    engine: Engine,
    max_component_bytes: usize,
    profile: ProfileContext,
}

/// A validated component ready for registration in its source Kernel.
#[derive(Debug)]
pub struct CompiledArtifact {
    kernel: u64,
    artifact: Artifact,
}

impl CompiledArtifact {
    pub fn manifest(&self) -> &Manifest {
        &self.artifact.manifest
    }
}

impl ArtifactCompiler {
    /// Compile and validate a component without executing it or reserving a slot.
    pub fn compile(&self, manifest: Manifest, bytes: &[u8]) -> Result<CompiledArtifact> {
        let profile = ObservationContext::capture(self.profile.clone());
        self.validate_input(&manifest, bytes, &profile)?;
        self.compile_validated(manifest, bytes, &profile)
    }

    fn validate_input(
        &self, manifest: &Manifest, bytes: &[u8], profile: &ObservationContext,
    ) -> Result<()> {
        profile.measure(ProfilePhase::ManifestValidate, || manifest.validate())?;
        Shared::check_size(bytes.len(), self.max_component_bytes)
    }

    fn compile_validated(
        &self, manifest: Manifest, bytes: &[u8], profile: &ObservationContext,
    ) -> Result<CompiledArtifact> {
        let component = profile.measure(ProfilePhase::Compile, || {
            Component::new(&self.engine, bytes).map_err(|e| Error::ComponentCompile(e.to_string()))
        })?;
        profile.measure(ProfilePhase::AbiValidate, || {
            Guest::validate(&self.engine, &component)
        })?;
        Ok(CompiledArtifact {
            kernel: self.kernel,
            artifact: Artifact {
                manifest,
                component,
            },
        })
    }
}

impl Kernel {
    /// Obtain a compiler that can be used independently of this Kernel's driver.
    pub fn compiler(&self) -> ArtifactCompiler {
        ArtifactCompiler {
            kernel: self.shared.state().kernel,
            engine: self.shared.engine.clone(),
            max_component_bytes: self.shared.limits.max_component_bytes,
            profile: self.shared.profile.clone(),
        }
    }

    /// Register a component compiled for this Kernel.
    /// Returns `Error::UnknownArtifact` for an artifact from another Kernel.
    pub fn install_compiled(&mut self, compiled: CompiledArtifact) -> Result<ArtifactId> {
        let guard = self.profile_context().begin(ProfilePhase::Install);
        guard.name(&compiled.manifest().id);
        let result = guard.scope(|| self.register_compiled(compiled));
        if let Ok(id) = &result {
            guard.artifact(*id);
        }
        guard.finish_result(&result);
        result
    }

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
            let compiler = self.compiler();
            compiler.validate_input(&manifest, bytes, &context)?;
            if self.shared.state().artifacts.len() >= self.shared.limits.max_artifacts {
                return Err(Error::ResourceLimit("artifacts".into()));
            }
            let compiled = compiler.compile_validated(manifest, bytes, &context)?;
            self.register_compiled(compiled)
        });
        if let Ok(id) = &result {
            guard.artifact(*id);
        }
        guard.finish_result(&result);
        result
    }

    fn register_compiled(&mut self, compiled: CompiledArtifact) -> Result<ArtifactId> {
        let mut state = self.shared.state();
        if compiled.kernel != state.kernel {
            return Err(Error::UnknownArtifact);
        }
        if state.artifacts.len() >= self.shared.limits.max_artifacts {
            return Err(Error::ResourceLimit("artifacts".into()));
        }
        let id = ArtifactId {
            kernel: state.kernel,
            serial: state.next()?,
        };
        state.artifacts.insert(id, compiled.artifact);
        Ok(id)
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
                return Err(Error::ArtifactInUse {
                    artifact,
                    instances,
                });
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
