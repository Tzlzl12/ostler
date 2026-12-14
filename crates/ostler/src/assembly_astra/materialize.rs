use super::*;
use crate::runtime::InstanceSpec;
use std::collections::BTreeMap;

fn environment(first: Option<&Component>, next: &Component) -> Result<(), AssemblyError> {
    if first.is_some_and(|c| !c.same_engine(next)) {
        return Err(AssemblyError::WrongEngine);
    }
    Ok(())
}

/// Resolve and retain exactly the compiled objects selected by batch key.
/// Two different compilations of identical bytes keep distinct permits.
pub fn resolve_compiled(
    request: CompiledAssemblyRequest<'_>, target: Option<RuntimeId>, limits: &PlanningLimits,
) -> Result<ActivationBatch, AssemblyError> {
    let mut budget = Budget::new(limits);
    count(
        request.candidates.len(),
        limits.max_candidates,
        "candidates",
    )?;
    let first = request.candidates.first().map(|c| c.component);
    let mut objects = Vec::new();
    let mut candidates = Vec::new();
    for candidate in request.candidates {
        budget.work(1)?;
        environment(first, candidate.component)?;
        objects.push(candidate.component);
        candidates.push(Candidate {
            key: candidate.key,
            label: candidate.label,
            info: candidate.component.info().clone(),
            directives: candidate.directives,
        });
    }
    let input = AssemblyRequest {
        candidates,
        roots: request.roots,
        existing: request.existing,
    };
    let plan = resolve::plan(&input, limits, &mut budget)?;
    let mut by_key = BTreeMap::new();
    for (candidate, component) in input.candidates.iter().zip(objects) {
        budget.lookup(by_key.len())?;
        by_key.insert(&candidate.key, component);
    }
    plan.batch(target, limits, &mut budget, |m| by_key.get(&m.key).copied())
}

impl AssemblyPlan {
    /// Every supplied entry, including unused material, must belong to the
    /// same Engine. A target is mandatory if any Existing input fixed a domain.
    pub fn materialize(
        &self, components: &[(ContentDigest, Component)], target: Option<RuntimeId>,
        limits: &PlanningLimits,
    ) -> Result<ActivationBatch, MaterializeError> {
        let mut budget = Budget::new(limits);
        count(components.len(), limits.max_candidates, "candidates")?;
        let mut by_digest = BTreeMap::new();
        for (digest, component) in components {
            budget.lookup(by_digest.len())?;
            budget.bytes(UNIT)?;
            budget.descriptor(component.info().descriptor())?;
            environment(components.first().map(|(_, c)| c), component)?;
            if digest != component.info().digest() || by_digest.insert(digest, component).is_some()
            {
                return Err(AssemblyError::InvalidInput {
                    reason: "incorrect or duplicate content digest",
                });
            }
        }
        self.batch(target, limits, &mut budget, |m| {
            by_digest.get(m.expected.digest()).copied()
        })
    }

    fn batch<'a>(
        &self, target: Option<RuntimeId>, limits: &PlanningLimits, budget: &mut Budget<'_>,
        lookup: impl Fn(&PlannedMember) -> Option<&'a Component>,
    ) -> Result<ActivationBatch, AssemblyError> {
        if self.runtime.is_some() && self.runtime != target {
            return Err(AssemblyError::WrongRuntime);
        }
        count(self.members.len(), limits.max_members, "members")?;
        let mut batch = ActivationBatch::new();
        for m in &self.members {
            budget.lookup(limits.max_candidates)?;
            budget.work(batch.len())?; // ActivationBatch::add checks every earlier key.
            budget.bytes(2 * UNIT)?;
            budget.bytes(m.key.as_str().len())?;
            let comparison = budget.output_descriptor(m.expected.descriptor())?;
            let Some(component) = lookup(m) else {
                budget.diagnostic(UNIT.saturating_add(m.key.as_str().len()))?;
                return Err(AssemblyError::MissingComponent { key: m.key.clone() });
            };
            // Independent inspection and compilation may not share the descriptor Arc.
            budget.work(comparison)?;
            if component.info() != &m.expected {
                budget.diagnostic(UNIT.saturating_add(m.key.as_str().len()))?;
                return Err(AssemblyError::ContentMismatch { key: m.key.clone() });
            }
            let mut spec = InstanceSpec::new(component);
            if let Some(label) = &m.label {
                budget.bytes(label.as_str().len())?;
                spec = spec.with_label(label.clone());
            }
            for (position, (alias, target)) in m.bindings.iter().enumerate() {
                // InstanceSpec::bind checks the import, tests uniqueness and inserts.
                budget.lookup(m.expected.descriptor().contract().imports().len())?;
                budget.lookup(position)?;
                budget.lookup(position)?;
                budget.bytes(UNIT)?;
                budget.bytes(alias.len())?;
                budget.bytes(target_bytes(target))?;
                spec =
                    spec.bind(alias, target.clone())
                        .map_err(|_| AssemblyError::InvalidInput {
                            reason: "invalid planned binding",
                        })?;
            }
            batch = batch
                .add(m.key.clone(), spec)
                .map_err(|_| AssemblyError::InvalidInput {
                    reason: "duplicate planned key",
                })?;
        }
        Ok(batch)
    }
}
