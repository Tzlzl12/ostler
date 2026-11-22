//! Pure declaration-graph checks shared by planning and lifecycle-locked activation.

use std::collections::{BTreeMap, BTreeSet};

use crate::{
    BindingTarget, CapabilityDecl, Error, InstanceId, Manifest, Result, manifest::validate_name,
};

pub(crate) struct ManifestNode<'a, B> {
    pub name: &'a str,
    pub manifest: &'a Manifest,
    pub bindings: &'a BTreeMap<String, B>,
}

pub(crate) fn validate_manifest_graph<B>(
    nodes: &[ManifestNode<'_, B>], active_names: &BTreeSet<&str>, remaining_instances: usize,
    target: impl Fn(&B) -> &BindingTarget,
    mut existing_provides: impl FnMut(InstanceId, &CapabilityDecl) -> Result<bool>,
) -> Result<Vec<usize>> {
    if nodes.is_empty() {
        return Err(Error::InvalidManifest("empty activation plan".into()));
    }
    if nodes.len() > remaining_instances {
        return Err(Error::ResourceLimit("instances".into()));
    }
    let mut names = BTreeMap::new();
    for (index, node) in nodes.iter().enumerate() {
        validate_name(node.name)?;
        if names.insert(node.name, index).is_some() || active_names.contains(node.name) {
            return Err(Error::DuplicateInstance(node.name.into()));
        }
    }
    let mut pending = vec![0usize; nodes.len()];
    let mut consumers = vec![Vec::new(); nodes.len()];
    for (index, node) in nodes.iter().enumerate() {
        for alias in node.bindings.keys() {
            if !node.manifest.dependencies.contains_key(alias) {
                return Err(Error::NotBound(alias.clone()));
            }
        }
        for (alias, dependency) in &node.manifest.dependencies {
            let Some(binding) = node.bindings.get(alias) else {
                if dependency.optional {
                    continue;
                }
                return Err(Error::MissingDependency {
                    instance: node.name.into(),
                    alias: alias.clone(),
                });
            };
            let compatible = match target(binding) {
                BindingTarget::Existing(id) => existing_provides(*id, &dependency.capability())?,
                BindingTarget::Batch(name) => {
                    let provider =
                        *names
                            .get(name.as_str())
                            .ok_or_else(|| Error::MissingDependency {
                                instance: node.name.into(),
                                alias: alias.clone(),
                            })?;
                    // Count each alias once, including aliases bound to the same provider.
                    pending[index] += 1;
                    consumers[provider].push(index);
                    nodes[provider]
                        .manifest
                        .provides_capability(&dependency.capability())
                }
            };
            if !compatible {
                return Err(Error::Incompatible(dependency.id.clone()));
            }
        }
    }
    let mut order = Vec::with_capacity(nodes.len());
    // Break ties by input index, including consumers that have just become ready.
    let mut ready: BTreeSet<_> = (0..nodes.len()).filter(|&i| pending[i] == 0).collect();
    while let Some(index) = ready.pop_first() {
        order.push(index);
        for &consumer in &consumers[index] {
            pending[consumer] -= 1;
            if pending[consumer] == 0 {
                ready.insert(consumer);
            }
        }
    }
    if order.len() != nodes.len() {
        return Err(Error::Cycle(
            nodes
                .iter()
                .enumerate()
                .filter(|(i, _)| pending[*i] != 0)
                .map(|(_, node)| node.name.into())
                .collect(),
        ));
    }
    Ok(order)
}
