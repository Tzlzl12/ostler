//! Declarative contracts, separate from component ABI types and runtime state.

use std::collections::{BTreeMap, BTreeSet};

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::{ArtifactId, Error, InstanceId, Result};

mod artifact;

pub(crate) const MAX_NAME_BYTES: usize = 128;

/// Business identity. Version matching is exact in the first protocol profile.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CapabilityDecl {
    pub name: String,
    pub version: Version,
}

/// One provided capability. The manifest map key is the capability name.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ProvidedCapability {
    pub version: Version,
    #[serde(default)]
    pub commands: BTreeMap<String, CommandDecl>,
}

/// Methods name the dependency aliases they may use. Empty means none are allowed.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct CommandDecl {
    #[serde(default)]
    pub dependencies: Vec<String>,
}

/// A local dependency. The manifest map key is the alias, not a second identity.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    pub id: String,
    pub version: Version,
    #[serde(default)]
    pub optional: bool,
}

impl Dependency {
    /// Diagnostic identity. Not stored separately from `id` and `version`.
    pub(crate) fn capability(&self) -> CapabilityDecl {
        CapabilityDecl {
            name: self.id.clone(),
            version: self.version.clone(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub version: Version,
    #[serde(default)]
    pub provides: BTreeMap<String, ProvidedCapability>,
    #[serde(default)]
    pub dependencies: BTreeMap<String, Dependency>,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self> {
        let manifest: Self =
            toml::from_str(text).map_err(|error| Error::InvalidManifest(error.to_string()))?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        validate_name(&self.id)?;
        for (alias, dependency) in &self.dependencies {
            validate_name(alias)?;
            validate_name(&dependency.id)?;
        }
        for (name, capability) in &self.provides {
            validate_name(name)?;
            for (method, command) in &capability.commands {
                validate_name(method)?;
                let mut seen = BTreeSet::new();
                for reference in &command.dependencies {
                    validate_name(reference)?;
                    if !seen.insert(reference.as_str()) {
                        return Err(Error::InvalidManifest(format!(
                            "duplicate command dependency: {reference}"
                        )));
                    }
                    if !self.dependencies.contains_key(reference) {
                        return Err(Error::InvalidManifest(format!(
                            "dangling command dependency: {reference}"
                        )));
                    }
                }
            }
        }
        Ok(())
    }

    /// Exact capability name and version. No range and no empty-command fallback.
    pub(crate) fn provides_capability(&self, capability: &CapabilityDecl) -> bool {
        self.provides_version(&capability.name, &capability.version)
    }

    pub(crate) fn provides_version(&self, name: &str, version: &Version) -> bool {
        self.provides
            .get(name)
            .is_some_and(|provided| &provided.version == version)
    }

    /// Resolve a declared method. Missing capability and missing method stay distinct.
    pub(crate) fn command(&self, capability: &str, method: &str) -> Result<&CommandDecl> {
        let provided = self
            .provides
            .get(capability)
            .ok_or_else(|| Error::NotBound(capability.to_owned()))?;
        provided
            .commands
            .get(method)
            .ok_or_else(|| Error::UnknownCommand {
                capability: capability.to_owned(),
                method: method.to_owned(),
            })
    }
}

/// Binding never silently selects or migrates to another provider.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BindingTarget {
    Existing(InstanceId),
    Batch(String),
}

#[derive(Clone, Debug)]
pub struct InstanceSpec {
    pub name: String,
    pub artifact: ArtifactId,
    pub bindings: BTreeMap<String, BindingTarget>,
}

impl InstanceSpec {
    pub fn new(name: impl Into<String>, artifact: ArtifactId) -> Self {
        Self {
            name: name.into(),
            artifact,
            bindings: BTreeMap::new(),
        }
    }

    pub fn bind(mut self, alias: impl Into<String>, target: BindingTarget) -> Self {
        self.bindings.insert(alias.into(), target);
        self
    }
}

pub(crate) fn validate_name(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > MAX_NAME_BYTES || !name.bytes().all(|b| b.is_ascii_graphic())
    {
        return Err(Error::InvalidManifest(
            "names must be 1..=128 visible ASCII bytes".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
