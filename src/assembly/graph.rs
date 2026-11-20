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
    let mut dependencies = vec![BTreeSet::new(); nodes.len()];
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
                    dependencies[index].insert(provider);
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
    let mut remaining: BTreeSet<_> = (0..nodes.len()).collect();
    while let Some(index) = remaining.iter().copied().find(|index| {
        dependencies[*index]
            .iter()
            .all(|provider| !remaining.contains(provider))
    }) {
        remaining.remove(&index);
        order.push(index);
    }
    if !remaining.is_empty() {
        return Err(Error::Cycle(
            remaining
                .iter()
                .map(|index| nodes[*index].name.into())
                .collect(),
        ));
    }
    Ok(order)
}
