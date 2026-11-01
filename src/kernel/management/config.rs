//! Optional host input: resolve permitted resource requests before creating a Kernel.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{ManagementError, PackageId, package};
use crate::{
    AssemblyError, AssemblyRequest, BindingTarget, InstanceSpec, Kernel, Limits, Phase,
    manifest::validate_name,
};

mod limits;

pub use limits::{LimitAllowance, LimitOverrides};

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

/// An optional host input document, not a runtime owner or authority to grant permissions.
///
/// Parsing in memory leaves paths as supplied. `read` resolves relative package
/// paths against the supplied configuration file's directory, not the current
/// directory at a later registration call. This is host authority, not guest data.
/// Roots may be absent for a registration-only document. Converting to an
/// activation request requires them. Neither parsing nor conversion registers,
/// drives or starts anything. Resolve file limits with host permission before
/// creating a Kernel. Assembly conversion never applies limits to an existing Kernel.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeConfig {
    /// Requests only: explicitly resolve with host permission before constructing a Kernel.
    #[serde(default)]
    pub limits: LimitOverrides,
    #[serde(default)]
    pub packages: Vec<PathBuf>,
    #[serde(default)]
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
        config.limits.validate()?;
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

    /// Resolve only resource requests; this performs no IO, assembly, or runtime creation.
    ///
    /// Missing requests preserve `defaults`. Each explicit request requires host
    /// permission, even if equal to the default. Permission limits file values, not
    /// trusted defaults. Inputs are unchanged; no value is silently clamped.
    /// Assembly fields need not be resolvable and are not inspected here.
    pub fn resolve_limits(
        &self, defaults: &Limits, allowed: &LimitAllowance,
    ) -> Result<Limits, ManagementError> {
        self.limits.resolve(defaults, allowed)
    }

    /// Translate this document's activation intent into the existing typed request.
    ///
    /// Reads registered package descriptions and instance snapshots only. The
    /// `packages` paths are not read or loaded here. Selection and activation
    /// revalidate the returned request; it is not a reservation.
    /// This does not resolve or apply file limits. If those requests are intended
    /// to take effect, use `resolve_limits` before constructing the Kernel.
    pub fn assembly_request(&self, kernel: &Kernel) -> Result<AssemblyRequest, ManagementError> {
        self.validate()?;
        if self.roots.is_empty() {
            return Err(AssemblyError::EmptyRoots.into());
        }
        let snapshots = kernel.instances();
        let mut existing = BTreeMap::new();
        let mut request = AssemblyRequest::new(self.roots.clone());
        for name in &self.allow_existing {
            let running = snapshots
                .iter()
                .find(|entry| entry.name == *name && entry.phase == Phase::Running);
            let entry = running.ok_or_else(|| {
                if snapshots.iter().any(|entry| entry.name == *name) {
                    ManagementError::ExistingNotRunning(name.clone())
                } else {
                    ManagementError::UnknownExisting(name.clone())
                }
            })?;
            existing.insert(name, entry.id);
            request = request.allow_existing(entry.id);
        }
        for instance in &self.instances {
            let registered = kernel.package(&instance.package).ok_or_else(|| {
                ManagementError::UnknownPackage {
                    instance: instance.name.clone(),
                    package: instance.package.clone(),
                }
            })?;
            let mut spec = InstanceSpec::new(&instance.name, registered.artifact());
            for (alias, target) in &instance.bindings {
                let binding = if self
                    .instances
                    .iter()
                    .any(|candidate| candidate.name == *target)
                {
                    BindingTarget::Batch(target.clone())
                } else if let Some(id) = existing.get(target) {
                    BindingTarget::Existing(*id)
                } else {
                    return Err(ManagementError::TargetNotAllowed {
                        instance: instance.name.clone(),
                        alias: alias.clone(),
                        target: target.clone(),
                    });
                };
                spec = spec.bind(alias, binding);
            }
            request = request.allow_start(spec);
        }
        Ok(request)
    }

    fn validate(&self) -> Result<(), ManagementError> {
        let check_name = |name: &str| {
            validate_name(name).map_err(|error| ManagementError::InvalidConfig(error.to_string()))
        };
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
