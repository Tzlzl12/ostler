//! Declarative contracts, separate from component ABI types and runtime state.

use std::collections::{BTreeMap, BTreeSet};

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::{ArtifactId, Error, InstanceId, Result};

pub(crate) const MAX_NAME_BYTES: usize = 128;

/// Business identity. Version matching is exact in the first protocol profile.
#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CapabilityDecl {
    pub name: String,
    pub version: Version,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    pub alias: String,
    pub capability: CapabilityDecl,
    #[serde(default)]
    pub optional: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub version: Version,
    #[serde(default)]
    pub provides: Vec<CapabilityDecl>,
    #[serde(default)]
    pub requires: Vec<Dependency>,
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
        let mut names = BTreeSet::new();
        for capability in &self.provides {
            validate_name(&capability.name)?;
            if !names.insert(&capability.name) {
                return Err(Error::InvalidManifest(
                    "duplicate provided capability".into(),
                ));
            }
        }
        names.clear();
        for dependency in &self.requires {
            validate_name(&dependency.alias)?;
            validate_name(&dependency.capability.name)?;
            if !names.insert(&dependency.alias) {
                return Err(Error::InvalidManifest("duplicate dependency alias".into()));
            }
        }
        Ok(())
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
