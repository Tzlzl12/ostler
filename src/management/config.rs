//! Host policy documents. Plugin manifests cannot grant this authority.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{ManagementError, PackageId, package};
use crate::manifest::validate_name;

/// A new-instance candidate authorized by the host, not an instruction to start it.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeInstance {
    pub name: String,
    pub package: PackageId,
    /// Dependency alias to an authorized new or existing instance name.
    #[serde(default)]
    pub bindings: BTreeMap<String, String>,
}

/// One enable request and its explicit package sources. No directory scanning.
///
/// Parsing in memory leaves paths as supplied. `read` resolves relative package
/// paths against the supplied configuration file's directory, not the current
/// directory at a later registration call. This is host authority, not guest data.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeConfig {
    #[serde(default)]
    pub packages: Vec<PathBuf>,
    pub roots: Vec<String>,
    #[serde(default)]
    pub instances: Vec<RuntimeInstance>,
    #[serde(default)]
    pub allow_existing: Vec<String>,
}

impl RuntimeConfig {
    pub fn parse(text: &str) -> Result<Self, ManagementError> {
        if text.len() > package::MAX_TEXT_BYTES {
            return Err(ManagementError::InvalidConfig(
                "configuration exceeds 64 KiB".into(),
            ));
        }
        let config: Self =
            toml::from_str(text).map_err(|error| ManagementError::ConfigSyntax(Box::new(error)))?;
        config.validate()?;
        Ok(config)
    }

    /// Synchronous, bounded file IO. Symlinks follow operating-system rules;
    /// relative paths use the given file's location, not its symlink target.
    pub fn read(path: impl AsRef<Path>) -> Result<Self, ManagementError> {
        let path = path.as_ref();
        let path = if path.is_absolute() {
            path.to_owned()
        } else {
            std::env::current_dir()
                .map_err(|source| ManagementError::Io {
                    path: PathBuf::from("."),
                    source,
                })?
                .join(path)
        };
        let mut config = Self::parse(&package::read_text(&path)?)?;
        let base = path.parent().expect("an absolute file path has a parent");
        for directory in &mut config.packages {
            if directory.is_relative() {
                *directory = base.join(&*directory);
            }
        }
        Ok(config)
    }

    pub(super) fn validate(&self) -> Result<(), ManagementError> {
        let check_name = |name: &str| {
            validate_name(name).map_err(|error| ManagementError::InvalidConfig(error.to_string()))
        };
        if self.roots.is_empty() {
            return Err(ManagementError::InvalidConfig(
                "roots must not be empty".into(),
            ));
        }
        let mut roots = BTreeSet::new();
        for root in &self.roots {
            check_name(root)?;
            if !roots.insert(root) {
                return Err(ManagementError::InvalidConfig(format!(
                    "duplicate root: {root}"
                )));
            }
        }
        if self.packages.iter().any(|path| path.as_os_str().is_empty()) {
            return Err(ManagementError::InvalidConfig("empty package path".into()));
        }
        let mut names = BTreeSet::new();
        for instance in &self.instances {
            check_name(&instance.name)?;
            check_name(&instance.package.id)?;
            if !names.insert(&instance.name) {
                return Err(ManagementError::InvalidConfig(format!(
                    "duplicate instance candidate: {}",
                    instance.name
                )));
            }
            for (alias, target) in &instance.bindings {
                check_name(alias)?;
                check_name(target)?;
            }
        }
        for name in &self.allow_existing {
            check_name(name)?;
        }
        Ok(())
    }
}
