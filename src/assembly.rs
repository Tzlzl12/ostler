//! Host-authorized provider selection. Planning does not own instances or run guests.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::{
    ArtifactId, BindingTarget, CapabilityDecl, Error, InstanceId, InstanceSpec, Kernel, Manifest,
    PackageRef, Phase, manifest::validate_name,
};
use crate::{observation::ObservationContext, profiler::ProfilePhase};

mod activation;
mod graph;

pub(crate) use graph::{ManifestNode, validate_manifest_graph};

pub use activation::{EnabledPlugins, InstanceStopResult, StopReport};

/// A fixed artifact or an indexed package snapshot, before package IO or compilation.
#[derive(Clone, Debug)]
pub enum PluginSource {
    Artifact(ArtifactId),
    Package(PackageRef),
}

impl From<ArtifactId> for PluginSource {
    fn from(artifact: ArtifactId) -> Self {
        Self::Artifact(artifact)
    }
}

impl From<PackageRef> for PluginSource {
    fn from(package: PackageRef) -> Self {
        Self::Package(package)
    }
}

/// An authorized possible start; an unselected package is never loaded.
#[derive(Clone, Debug)]
pub struct InstanceCandidate {
    pub name: String,
    pub source: PluginSource,
    pub bindings: BTreeMap<String, BindingTarget>,
}

impl InstanceCandidate {
    pub fn new(name: impl Into<String>, source: impl Into<PluginSource>) -> Self {
        Self {
            name: name.into(),
            source: source.into(),
            bindings: BTreeMap::new(),
        }
    }

    pub fn bind(mut self, alias: impl Into<String>, target: BindingTarget) -> Self {
        self.bindings.insert(alias.into(), target);
        self
    }
}

impl From<InstanceSpec> for InstanceCandidate {
    fn from(spec: InstanceSpec) -> Self {
        Self {
            name: spec.name,
            source: PluginSource::Artifact(spec.artifact),
            bindings: spec.bindings,
        }
    }
}

/// A per-request allowlist, not a scan of all installed plugins.
///
/// Roots name new instances in `allow_start`. Unselected candidates never start.
/// Explicit `InstanceCandidate::bind` overrides must also target this allowlist.
/// Optional dependencies without an override stay unbound.
#[derive(Clone, Debug)]
pub struct AssemblyRequest {
    roots: Vec<String>,
    candidates: Vec<InstanceCandidate>,
    existing: BTreeSet<InstanceId>,
}

impl AssemblyRequest {
    pub fn new(roots: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            roots: roots.into_iter().map(Into::into).collect(),
            candidates: Vec::new(),
            existing: BTreeSet::new(),
        }
    }

    /// Permit this new instance to start if it is a root or a selected dependency.
    pub fn allow_start(mut self, candidate: impl Into<InstanceCandidate>) -> Self {
        self.candidates.push(candidate.into());
        self
    }

    /// Permit an already-running instance as a provider. Repeating an ID is a no-op.
    pub fn allow_existing(mut self, instance: InstanceId) -> Self {
        self.existing.insert(instance);
        self
    }
}

/// A frozen selection, not a reservation or a guarantee that activation will succeed.
///
/// Consume with `Kernel::prepare_activation`, which prepares selected packages and
/// revalidates current state. Selection never changes after planning.
#[derive(Debug)]
pub struct AssemblyPlan {
    kernel: u64,
    dependency_starts: BTreeSet<String>,
    roots: Vec<String>,
    starts: Vec<InstanceCandidate>,
    reused: Vec<InstanceId>,
    initialization_order: Vec<String>,
}

impl AssemblyPlan {
    /// Requested roots, in request order. Existing instances are never roots.
    pub fn roots(&self) -> &[String] {
        &self.roots
    }

    /// Selected new instances, in `allow_start` insertion order.
    /// Activation returns IDs in this same order, not initialization order.
    pub fn starts(&self) -> &[InstanceCandidate] {
        &self.starts
    }

    /// Only the existing providers actually referenced by this plan, in ID order.
    pub fn reused(&self) -> &[InstanceId] {
        &self.reused
    }

    /// Dependency-first order of new instance names, checked against current state.
    pub fn initialization_order(&self) -> &[String] {
        &self.initialization_order
    }
}

/// A choice presented in an ambiguity diagnostic, not an additional registry entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderCandidate {
    pub name: String,
    pub target: BindingTarget,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum AssemblyError {
    #[error("assembly plan belongs to another Kernel")]
    ForeignKernel,
    #[error("assembly requires at least one root")]
    EmptyRoots,
    #[error("duplicate assembly root: {0}")]
    DuplicateRoot(String),
    #[error("root is not allowed to start: {0}")]
    RootNotAllowed(String),
    #[error("target {target:?} is not allowed for {instance}.{alias}")]
    TargetNotAllowed {
        instance: String,
        alias: String,
        target: BindingTarget,
    },
    #[error("no eligible provider for {instance}.{alias}: {capability:?}")]
    MissingProvider {
        instance: String,
        alias: String,
        capability: Box<CapabilityDecl>,
    },
    #[error("ambiguous provider for {instance}.{alias}: {capability:?}; choices: {candidates:?}")]
    AmbiguousProvider {
        instance: String,
        alias: String,
        capability: Box<CapabilityDecl>,
        candidates: Vec<ProviderCandidate>,
    },
    #[error(transparent)]
    Kernel(#[from] Error),
}

struct AvailableProvider {
    identity: ProviderCandidate,
    manifest: Manifest,
    start: Option<usize>,
}

impl Kernel {
    /// Resolve declared dependencies using only the request's authorized candidates.
    ///
    /// This does not instantiate, initialize, allocate instance IDs, or enqueue work.
    /// Explicit overrides are strict; automatic selection needs exactly one candidate
    /// matching both capability name and exact version. Self is not an auto candidate.
    /// All candidate identities and explicit overrides are checked, even if unused;
    /// missing dependencies and cycles are checked only in the selected start graph.
    pub fn assemble(
        &self, request: AssemblyRequest,
    ) -> std::result::Result<AssemblyPlan, AssemblyError> {
        self.assemble_profiled(request, &self.profile_context())
    }

    pub(crate) fn assemble_profiled(
        &self, request: AssemblyRequest, profile: &ObservationContext,
    ) -> std::result::Result<AssemblyPlan, AssemblyError> {
        profile.observe(ProfilePhase::Assemble, |context| {
            let AssemblyRequest {
                roots,
                mut candidates,
                existing,
            } = request;
            if roots.is_empty() {
                return Err(AssemblyError::EmptyRoots);
            }
            let (names, providers) = context.measure(ProfilePhase::CandidateSelection, || {
                let active_names: BTreeSet<_> = self
                    .instances()
                    .into_iter()
                    .filter(|instance| instance.phase != Phase::Ended)
                    .map(|instance| instance.name)
                    .collect();
                let mut names = BTreeMap::new();
                let mut providers = Vec::new();
                for (index, spec) in candidates.iter().enumerate() {
                    validate_name(&spec.name)?;
                    if names.insert(spec.name.clone(), index).is_some()
                        || active_names.contains(&spec.name)
                    {
                        return Err(Error::DuplicateInstance(spec.name.clone()).into());
                    }
                    providers.push(AvailableProvider {
                        identity: ProviderCandidate {
                            name: spec.name.clone(),
                            target: BindingTarget::Batch(spec.name.clone()),
                        },
                        manifest: self.source_manifest(&spec.source)?,
                        start: Some(index),
                    });
                }
                for id in existing {
                    self.authorize_existing(id)?;
                    let snapshot = self.snapshot(id)?;
                    if snapshot.phase != Phase::Running {
                        return Err(Error::Revoked.into());
                    }
                    providers.push(AvailableProvider {
                        identity: ProviderCandidate {
                            name: snapshot.name,
                            target: BindingTarget::Existing(id),
                        },
                        manifest: self.instance_manifest(id)?,
                        start: None,
                    });
                }
                // Validate overrides before selecting any graph. Bad configuration must not
                // be repaired by falling back to a different otherwise-eligible provider.
                for (index, spec) in candidates.iter().enumerate() {
                    for (alias, target) in &spec.bindings {
                        let dependency = providers[index]
                            .manifest
                            .dependencies
                            .get(alias)
                            .ok_or_else(|| Error::NotBound(alias.clone()))?;
                        let provider = providers
                            .iter()
                            .find(|provider| &provider.identity.target == target)
                            .ok_or_else(|| AssemblyError::TargetNotAllowed {
                                instance: spec.name.clone(),
                                alias: alias.clone(),
                                target: target.clone(),
                            })?;
                        if !provider
                            .manifest
                            .provides_capability(&dependency.capability())
                        {
                            return Err(Error::Incompatible(dependency.id.clone()).into());
                        }
                    }
                }
                Ok::<_, AssemblyError>((names, providers))
            })?;
            let (starts, reused, dependency_starts) =
                context.measure(ProfilePhase::DependencyExpansion, || {
                    let mut selected = vec![false; candidates.len()];
                    let mut pending = VecDeque::new();
                    let mut seen_roots = BTreeSet::new();
                    for root in &roots {
                        validate_name(root)?;
                        if !seen_roots.insert(root) {
                            return Err(AssemblyError::DuplicateRoot(root.clone()));
                        }
                        let index = *names
                            .get(root)
                            .ok_or_else(|| AssemblyError::RootNotAllowed(root.clone()))?;
                        selected[index] = true;
                        pending.push_back(index);
                    }
                    let mut reused = BTreeSet::new();
                    let mut dependency_starts = BTreeSet::new();
                    while let Some(index) = pending.pop_front() {
                        for (alias, dependency) in &providers[index].manifest.dependencies {
                            let provider =
                                if let Some(target) = candidates[index].bindings.get(alias) {
                                    providers
                                        .iter()
                                        .find(|provider| &provider.identity.target == target)
                                        .expect("validated override")
                                } else {
                                    if dependency.optional {
                                        continue;
                                    }
                                    let required = dependency.capability();
                                    let eligible: Vec<_> = providers
                                        .iter()
                                        .filter(|provider| {
                                            provider.start != Some(index)
                                                && provider.manifest.provides_capability(&required)
                                        })
                                        .collect();
                                    match eligible.as_slice() {
                                        [] => {
                                            return Err(AssemblyError::MissingProvider {
                                                instance: candidates[index].name.clone(),
                                                alias: alias.clone(),
                                                capability: Box::new(required),
                                            });
                                        }
                                        [provider] => *provider,
                                        _ => {
                                            let mut choices: Vec<_> = eligible
                                                .iter()
                                                .map(|provider| provider.identity.clone())
                                                .collect();
                                            choices.sort_by(|a, b| a.name.cmp(&b.name));
                                            return Err(AssemblyError::AmbiguousProvider {
                                                instance: candidates[index].name.clone(),
                                                alias: alias.clone(),
                                                capability: Box::new(dependency.capability()),
                                                candidates: choices,
                                            });
                                        }
                                    }
                                };
                            candidates[index]
                                .bindings
                                .insert(alias.clone(), provider.identity.target.clone());
                            if let Some(next) = provider.start {
                                if !selected[next] {
                                    self.authorize_dependency_start(&candidates[next].name)?;
                                    dependency_starts.insert(candidates[next].name.clone());
                                    selected[next] = true;
                                    pending.push_back(next);
                                }
                            } else if let BindingTarget::Existing(id) = &provider.identity.target {
                                reused.insert(*id);
                            }
                        }
                    }
                    let starts: Vec<_> = candidates
                        .into_iter()
                        .enumerate()
                        .filter_map(|(index, spec)| selected[index].then_some(spec))
                        .collect();
                    Ok::<_, AssemblyError>((starts, reused, dependency_starts))
                })?;
            let order = context.measure(ProfilePhase::GraphValidate, || {
                self.validate_candidates(&starts)
            })?;
            for spec in &starts {
                for (alias, provider) in &spec.bindings {
                    let binding = context.begin(ProfilePhase::Binding);
                    if let PluginSource::Artifact(artifact) = &spec.source {
                        binding.artifact(*artifact);
                    }
                    binding.binding(&spec.name, alias, provider);
                    binding.finish(crate::ProfileOutcome::Success);
                }
            }
            let initialization_order = order
                .into_iter()
                .map(|index| starts[index].name.clone())
                .collect();
            Ok(AssemblyPlan {
                kernel: self.shared.state().kernel,
                dependency_starts,
                roots,
                starts,
                reused: reused.into_iter().collect(),
                initialization_order,
            })
        })
    }

    fn source_manifest(&self, source: &PluginSource) -> crate::Result<Manifest> {
        match source {
            PluginSource::Artifact(artifact) => self.artifact_manifest(*artifact),
            PluginSource::Package(package) => {
                self.shared.policy().check_package(package.directory())?;
                Ok(package.manifest().clone())
            }
        }
    }

    fn validate_candidates(&self, candidates: &[InstanceCandidate]) -> crate::Result<Vec<usize>> {
        let instances = self.instances();
        let active_names: BTreeSet<_> = instances
            .iter()
            .filter(|instance| instance.phase != Phase::Ended)
            .map(|instance| instance.name.as_str())
            .collect();
        let remaining_instances = self
            .shared
            .limits
            .max_instances
            .saturating_sub(active_names.len());
        if candidates.len() > remaining_instances {
            return Err(Error::ResourceLimit("instances".into()));
        }
        let manifests = candidates
            .iter()
            .map(|candidate| self.source_manifest(&candidate.source))
            .collect::<crate::Result<Vec<_>>>()?;
        let nodes: Vec<_> = candidates
            .iter()
            .zip(&manifests)
            .map(|(candidate, manifest)| ManifestNode {
                name: &candidate.name,
                manifest,
                bindings: &candidate.bindings,
            })
            .collect();
        validate_manifest_graph(
            &nodes,
            &active_names,
            remaining_instances,
            |id, capability| {
                self.authorize_existing(id)?;
                if self.snapshot(id)?.phase != Phase::Running {
                    return Err(Error::Revoked);
                }
                Ok(self.instance_manifest(id)?.provides_capability(capability))
            },
        )
    }
}
