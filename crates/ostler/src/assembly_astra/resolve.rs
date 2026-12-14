use super::*;
use crate::{Import, PluginContract, Requirement, runtime::graph::Graph};
use std::collections::{BTreeMap, BTreeSet};

/// Resolve just the reachable graph after checking the entire input.
pub fn resolve(
    request: AssemblyRequest, limits: &PlanningLimits,
) -> Result<AssemblyPlan, AssemblyError> {
    plan(&request, limits, &mut Budget::new(limits))
}

type Providers<'a> = BTreeMap<BindingTarget, &'a PluginContract>;
type Exports<'a> = BTreeMap<&'a CapabilityId, Vec<(&'a BindingTarget, &'a PluginContract)>>;

pub(super) fn plan(
    input: &AssemblyRequest, limits: &PlanningLimits, budget: &mut Budget<'_>,
) -> Result<AssemblyPlan, AssemblyError> {
    let runtime = budget.validate(input)?;
    let mut candidates = BTreeMap::new();
    let mut providers = Providers::new();
    for c in &input.candidates {
        budget.lookup(candidates.len())?;
        candidates.insert(&c.key, c);
        budget.lookup(providers.len())?;
        providers.insert(
            BindingTarget::New(c.key.clone()),
            c.info.descriptor().contract(),
        );
    }
    for e in &input.existing {
        budget.lookup(providers.len())?;
        providers.insert(BindingTarget::Existing(e.info.id()), e.info.contract());
    }
    // Buckets inherit stable identity order. No choice depends on this order.
    let mut exports = Exports::new();
    for (target, &contract) in &providers {
        for (cap, _) in contract.exports() {
            budget.lookup(exports.len())?;
            budget.bytes(UNIT)?;
            exports.entry(cap).or_default().push((target, contract));
        }
    }
    let mut selected = BTreeSet::new();
    let mut pending = Vec::new();
    // The LIFO frontier should expand roots in caller order.
    for key in input.roots.iter().rev() {
        select(key, &mut selected, &mut pending, limits, budget)?;
    }
    let mut members = BTreeMap::new();
    while let Some(key) = pending.pop() {
        budget.lookup(candidates.len())?;
        let candidate = candidates[key];
        let contract = candidate.info.descriptor().contract();
        let mut directives = BTreeMap::new();
        for (alias, directive) in &candidate.directives {
            budget.lookup(contract.imports().len())?;
            if contract.import(alias).is_none() {
                return Err(Site {
                    key,
                    alias,
                    import: None,
                }
                .invalid(BindingFailure::UnknownAlias, budget)?);
            }
            budget.lookup(directives.len())?;
            directives.insert(alias.as_ref(), directive);
        }
        // Both iterators have lexical alias order. Consume each directive once.
        let mut directives = directives.into_iter().peekable();
        let mut bindings = Vec::new();
        for (alias, import) in contract.imports() {
            budget.work(1)?;
            let site = Site {
                key,
                alias,
                import: Some(import),
            };
            let directive = directives
                .next_if(|(name, _)| *name == alias)
                .map(|(_, directive)| directive)
                .unwrap_or(match import.requirement() {
                    Requirement::Required => &BindingDirective::Auto,
                    Requirement::Optional => &BindingDirective::Unbound,
                });
            let target = match directive {
                BindingDirective::Unbound if import.requirement() == Requirement::Required => {
                    return Err(site.invalid(BindingFailure::RequiredUnbound, budget)?);
                }
                BindingDirective::Unbound => continue,
                BindingDirective::Bind(target) => {
                    if matches!(target, BindingTarget::New(k) if k == key) {
                        return Err(site.invalid(BindingFailure::SelfBinding, budget)?);
                    }
                    budget.lookup(providers.len())?;
                    let Some(contract) = providers.get(target) else {
                        return Err(site.invalid(BindingFailure::UnknownTarget, budget)?);
                    };
                    budget.work(import.methods().len())?;
                    if let Err(e) = ostler_contract::matches(import, contract) {
                        return Err(site.invalid(BindingFailure::Incompatible(e), budget)?);
                    }
                    target
                }
                BindingDirective::Auto => {
                    budget.lookup(exports.len())?;
                    let bucket = exports
                        .get(import.capability())
                        .map(Vec::as_slice)
                        .unwrap_or_default();
                    let Some(target) = site.auto(import, bucket, limits, budget)? else {
                        continue;
                    };
                    target
                }
            };
            budget.bytes(UNIT)?;
            budget.bytes(alias.len())?;
            budget.bytes(target_bytes(target))?;
            if let BindingTarget::New(k) = target {
                // Both the index and explicit directives outlive traversal.
                select(k, &mut selected, &mut pending, limits, budget)?;
            }
            bindings.push((alias.into(), target.clone()));
        }
        budget.lookup(members.len())?;
        members.insert(
            key,
            PlannedMember {
                key: key.clone(),
                label: candidate.label.clone(),
                expected: candidate.info.clone(),
                bindings: bindings.into_boxed_slice(),
            },
        );
    }
    let members: Box<[_]> = members.into_values().collect();
    verify(&members, limits, budget)?;
    Ok(AssemblyPlan { runtime, members })
}

fn select<'a>(
    key: &'a BatchKey, selected: &mut BTreeSet<&'a BatchKey>, pending: &mut Vec<&'a BatchKey>,
    limits: &PlanningLimits, budget: &mut Budget<'_>,
) -> Result<(), AssemblyError> {
    budget.lookup(selected.len())?;
    if selected.insert(key) {
        count(selected.len(), limits.max_members, "members")?;
        pending.push(key);
    }
    Ok(())
}

struct Site<'a> {
    key: &'a BatchKey,
    alias: &'a str,
    import: Option<&'a Import>,
}

impl Site<'_> {
    fn diagnostic(&self, budget: &mut Budget<'_>) -> Result<usize, AssemblyError> {
        let cap = self.import.map_or(0, |i| i.capability().to_string().len());
        let size = UNIT
            .saturating_add(self.key.as_str().len())
            .saturating_add(self.alias.len())
            .saturating_add(cap);
        budget.diagnostic(size)
    }

    fn invalid(
        &self, reason: BindingFailure, budget: &mut Budget<'_>,
    ) -> Result<AssemblyError, AssemblyError> {
        self.diagnostic(budget)?;
        Ok(AssemblyError::InvalidBinding {
            consumer: self.key.clone(),
            alias: self.alias.into(),
            capability: self.import.map(|i| i.capability().clone()),
            reason,
        })
    }

    fn auto<'a>(
        &self, import: &Import, bucket: &[(&'a BindingTarget, &PluginContract)],
        limits: &PlanningLimits, budget: &mut Budget<'_>,
    ) -> Result<Option<&'a BindingTarget>, AssemblyError> {
        let mut first = None;
        let mut matches = 0;
        let mut sample = Vec::new();
        let mut remaining = limits.max_diagnostic_bytes;
        for &(target, provider) in bucket {
            budget.work(1)?;
            if matches!(target, BindingTarget::New(k) if k == self.key) {
                continue;
            }
            budget.work(import.methods().len())?;
            if ostler_contract::matches(import, provider).is_err() {
                continue;
            }
            matches += 1;
            first.get_or_insert(target);
            if sample.len() < limits.max_diagnostics
                && let Some(rest) = remaining
                    .checked_sub(UNIT)
                    .and_then(|n| n.checked_sub(target_bytes(target)))
            {
                remaining = rest;
                sample.push(target);
            }
        }
        if matches == 1 || (matches == 0 && import.requirement() == Requirement::Optional) {
            return Ok(first);
        }
        let mut bytes = self.diagnostic(budget)?;
        let consumer = self.key.clone();
        let alias = self.alias.into();
        let capability = Some(import.capability().clone());
        if matches == 0 {
            return Err(AssemblyError::MissingProvider {
                consumer,
                alias,
                capability,
            });
        }
        let mut targets = Vec::new();
        for target in sample {
            let Some(rest) = bytes
                .checked_sub(UNIT)
                .and_then(|n| n.checked_sub(target_bytes(target)))
            else {
                break;
            };
            budget.work(1)?;
            bytes = rest;
            targets.push(target.clone());
        }
        Err(AssemblyError::AmbiguousProviders {
            consumer,
            alias,
            capability,
            count: matches,
            truncated: targets.len() != matches,
            targets: targets.into_boxed_slice(),
        })
    }
}

fn verify(
    members: &[PlannedMember], limits: &PlanningLimits, budget: &mut Budget<'_>,
) -> Result<(), AssemblyError> {
    let mut graph = Graph::new(members.len());
    for (index, member) in members.iter().enumerate() {
        budget.lookup(members.len())?;
        for (alias, target) in &member.bindings {
            budget.work(1)?;
            if let BindingTarget::New(key) = target {
                budget.lookup(members.len())?;
                let provider = members.binary_search_by(|m| m.key.cmp(key)).map_err(|_| {
                    AssemblyError::InvalidInput {
                        reason: "unselected provider",
                    }
                })?;
                graph.bind(index, alias, provider);
            }
        }
    }
    let Err(cycle) = graph.order() else {
        return Ok(());
    };
    let mut path = Vec::new();
    let mut bytes = limits.max_diagnostic_bytes;
    for &(from, alias, to) in cycle.iter().take(limits.max_diagnostics) {
        budget.work(1)?;
        let consumer = &members[from].key;
        let provider = &members[to].key;
        let Some(rest) = bytes
            .checked_sub(UNIT)
            .and_then(|n| n.checked_sub(alias.len()))
            .and_then(|n| n.checked_sub(consumer.as_str().len()))
            .and_then(|n| n.checked_sub(provider.as_str().len()))
        else {
            break;
        };
        bytes = rest;
        path.push(CycleEdge {
            consumer: consumer.clone(),
            alias: alias.into(),
            provider: provider.clone(),
        });
    }
    Err(AssemblyError::Cycle {
        truncated: path.len() != cycle.len(),
        path: path.into_boxed_slice(),
    })
}
