//! Source-neutral runtime choices and values, independent of host behavior grants.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{ManagementError, PackageId, package};
use crate::kernel::profiler::{ProfileContext, ProfilePhase};
use crate::{
    AssemblyError, AssemblyRequest, BindingTarget, InstanceSpec, Kernel, Limits, Phase,
    manifest::validate_name,
};

mod builder;
mod limits;

pub use builder::KernelBuilder;

pub use limits::{LimitAllowance, LimitOverrides};

/// A candidate for this request, not an instruction to start or a behavior grant.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeInstance {
    pub name: String,
    pub package: PackageId,
    /// Dependency alias to an authorized new or existing instance name.
    #[serde(default)]
    pub bindings: BTreeMap<String, String>,
}

/// Runtime choices constructed in Rust or deserialized from a document.
///
/// Parsing in memory leaves paths as supplied. `read` resolves relative package
/// paths against that file's directory. The standalone read is explicit host IO;
/// a KernelBuilder additionally checks its program-side behavior policy.
/// Roots may be absent for registration only. Parsing and assembly conversion
/// never register, drive, or start anything. Use the unified preparation/configure
/// entry points to apply parameters; assembly conversion alone does not apply them.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeConfig {
    /// Optional runtime values. Absent values use the entry point's defaults.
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
        Self::read_profiled(path, &ProfileContext::default())
    }

    pub(super) fn read_profiled(
        path: impl AsRef<Path>, profile: &ProfileContext,
    ) -> Result<Self, ManagementError> {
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
        let text = profile.measure(ProfilePhase::ConfigurationRead, || {
            package::read_text(&path)
        })?;
        let mut config =
            profile.measure(ProfilePhase::ConfigurationValidate, || Self::parse(&text))?;
        let base = path.parent().expect("an absolute file path has a parent");
        for directory in &mut config.packages {
            if directory.is_relative() {
                *directory = base.join(&*directory);
            }
        }
        Ok(config)
    }

    /// Resolve legal runtime values using library defaults, with no extra policy.
    /// This performs no IO, assembly, or runtime creation.
    pub fn resolve_limits(&self) -> Result<Limits, ManagementError> {
        self.resolve_limits_with(&Limits::default(), None)
    }

    /// Resolve with optional host defaults and request restrictions.
    ///
    /// Absence of an allowance accepts legal values. `Some(Default::default())`
    /// instead rejects every explicit override, even one equal to the default.
    /// Neither mode changes the inputs or silently clamps requests.
    pub fn resolve_limits_with(
        &self, defaults: &Limits, allowed: Option<&LimitAllowance>,
    ) -> Result<Limits, ManagementError> {
        self.limits.resolve(defaults, allowed)
    }

    /// Translate this document's activation intent into the existing typed request.
    ///
    /// Reads registered package descriptions and instance snapshots only. The
    /// `packages` paths are not read or loaded here. Selection and activation
    /// revalidate the returned request; it is not a reservation.
    /// This does not resolve or apply runtime parameters. Use builder preparation
    /// or `Kernel::configure` when those requests must be applied as well.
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
            kernel.authorize_existing(entry.id)?;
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

    pub(super) fn validate(&self) -> Result<(), ManagementError> {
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
