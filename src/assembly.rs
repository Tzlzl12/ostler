//! Host-authorized provider selection. Planning does not own instances or run guests.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::kernel::profiler::{ProfileContext, ProfilePhase};
use crate::{
    BindingTarget, CapabilityDecl, Error, InstanceId, InstanceSpec, Kernel, Manifest, Phase,
    manifest::validate_name,
};

/// A per-request allowlist, not a scan of all installed plugins.
///
/// Roots name new instances in `allow_start`. Unselected candidates never start.
/// Explicit `InstanceSpec::bind` overrides must also target this allowlist.
/// Optional dependencies without an override stay unbound.
#[derive(Clone, Debug)]
pub struct AssemblyRequest {
    roots: Vec<String>,
    candidates: Vec<InstanceSpec>,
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
    pub fn allow_start(mut self, spec: InstanceSpec) -> Self {
        self.candidates.push(spec);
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
/// Consume with `into_specs` and pass to `Kernel::activate`, which revalidates current
/// state. New providers never cause this plan or running instances to be rebound.
#[derive(Debug)]
pub struct AssemblyPlan {
    roots: Vec<String>,
    starts: Vec<InstanceSpec>,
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
    pub fn starts(&self) -> &[InstanceSpec] {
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

    /// Hand the frozen bindings to the existing activation/rollback machinery.
    pub fn into_specs(self) -> Vec<InstanceSpec> {
        self.starts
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
        self.assemble_profiled(request, self.profile_context())
    }

    pub(crate) fn assemble_profiled(
        &self, request: AssemblyRequest, profile: &ProfileContext,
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
                        manifest: self.artifact_manifest(spec.artifact)?,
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
                            .requires
                            .iter()
                            .find(|dependency| &dependency.alias == alias)
                            .ok_or_else(|| Error::NotBound(alias.clone()))?;
                        let provider = providers
                            .iter()
                            .find(|provider| &provider.identity.target == target)
                            .ok_or_else(|| AssemblyError::TargetNotAllowed {
                                instance: spec.name.clone(),
                                alias: alias.clone(),
                                target: target.clone(),
                            })?;
                        if !provider.manifest.provides.contains(&dependency.capability) {
                            return Err(
                                Error::Incompatible(dependency.capability.name.clone()).into()
                            );
                        }
                    }
                }
                Ok::<_, AssemblyError>((names, providers))
            })?;
            let (starts, reused) = context.measure(ProfilePhase::DependencyExpansion, || {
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
                while let Some(index) = pending.pop_front() {
                    for dependency in &providers[index].manifest.requires {
                        let provider = if let Some(target) =
                            candidates[index].bindings.get(&dependency.alias)
                        {
                            providers
                                .iter()
                                .find(|provider| &provider.identity.target == target)
                                .expect("validated override")
                        } else {
                            if dependency.optional {
                                continue;
                            }
                            let eligible: Vec<_> = providers
                                .iter()
                                .filter(|provider| {
                                    provider.start != Some(index)
                                        && provider
                                            .manifest
                                            .provides
                                            .contains(&dependency.capability)
                                })
                                .collect();
                            match eligible.as_slice() {
                                [] => {
                                    return Err(AssemblyError::MissingProvider {
                                        instance: candidates[index].name.clone(),
                                        alias: dependency.alias.clone(),
                                        capability: Box::new(dependency.capability.clone()),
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
                                        alias: dependency.alias.clone(),
                                        capability: Box::new(dependency.capability.clone()),
                                        candidates: choices,
                                    });
                                }
                            }
                        };
                        candidates[index]
                            .bindings
                            .insert(dependency.alias.clone(), provider.identity.target.clone());
                        if let Some(next) = provider.start {
                            if !selected[next] {
                                self.authorize_dependency_start(&candidates[next].name)?;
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
                Ok::<_, AssemblyError>((starts, reused))
            })?;
            let order = context.measure(ProfilePhase::GraphValidate, || {
                self.validate_activation(&starts)
            })?;
            for spec in &starts {
                for (alias, provider) in &spec.bindings {
                    let binding = context.begin(ProfilePhase::Binding);
                    binding.artifact(spec.artifact);
                    binding.binding(&spec.name, alias, provider);
                    binding.finish(crate::ProfileOutcome::Success);
                }
            }
            let initialization_order = order
                .into_iter()
                .map(|index| starts[index].name.clone())
                .collect();
            Ok(AssemblyPlan {
                roots,
                starts,
                reused: reused.into_iter().collect(),
                initialization_order,
            })
        })
    }
}
