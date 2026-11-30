//! Source-neutral runtime choices and values, independent of host behavior grants.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{
    AssemblyError, AssemblyRequest, BindingTarget, InstanceCandidate, Kernel, LimitAllowance,
    LimitOverrides, Limits, ManagementError, PackageId, Phase, PluginCollection, PluginSource,
    manifest::validate_name, observation::ObservationContext, package, profiler::ProfilePhase,
};

mod application;
mod builder;

pub use builder::KernelBuilder;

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
/// Parsing in memory leaves paths as supplied. `read` resolves relative collection
/// index paths against that file's directory. The standalone read is explicit host IO;
/// a KernelBuilder additionally checks its program-side behavior policy.
/// Roots may be absent for an empty operation. Parsing and assembly conversion
/// never load, compile, drive, or start anything. Use preparation/configure to
/// apply parameters; assembly conversion alone does not apply them.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeConfig {
    /// Optional runtime values. Absent values use the entry point's defaults.
    #[serde(default)]
    pub limits: LimitOverrides,
    #[serde(default)]
    pub collections: Vec<PathBuf>,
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
        Self::read_profiled(path, &ObservationContext::default())
    }

    fn read_profiled(
        path: impl AsRef<Path>, profile: &ObservationContext,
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
        for index in &mut config.collections {
            if index.is_relative() {
                *index = base.join(&*index);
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
    /// Uses immutable collection declarations and registered package snapshots only.
    /// No index, manifest or component file is read. Collection identities take
    /// precedence over registrations; duplicate identities across indexes fail.
    /// Selection and activation revalidate the request; it is not a reservation.
    /// Runtime parameters are not resolved or applied by this conversion.
    /// Each snapshot's canonical index directory is authorized here, including
    /// snapshots read explicitly by the host. This grants no recursive access:
    /// selected package directories are separately authorized during assembly.
    pub fn assembly_request(
        &self, kernel: &Kernel, collections: &[PluginCollection],
    ) -> Result<AssemblyRequest, ManagementError> {
        self.validate()?;
        if self.roots.is_empty() {
            return Err(AssemblyError::EmptyRoots.into());
        }
        let mut indexed = BTreeMap::new();
        for collection in collections {
            kernel.authorize_package_directory(collection.directory())?;
            for package in collection.packages() {
                match indexed.entry(package.identity()) {
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        entry.insert(package);
                    }
                    std::collections::btree_map::Entry::Occupied(entry) => {
                        return Err(ManagementError::DuplicatePackage(entry.key().clone()));
                    }
                }
            }
        }
        let snapshots = if self.allow_existing.is_empty() {
            Vec::new()
        } else {
            kernel.instances()
        };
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
            let source = if let Some(package) = indexed.get(&instance.package) {
                PluginSource::Package((*package).clone())
            } else {
                let registered = kernel.package(&instance.package).ok_or_else(|| {
                    ManagementError::UnknownPackage {
                        instance: instance.name.clone(),
                        package: instance.package.clone(),
                    }
                })?;
                kernel.authorize_package_directory(registered.directory())?;
                PluginSource::Artifact(registered.artifact())
            };
            let mut spec = InstanceCandidate::new(&instance.name, source);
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

    pub(crate) fn validate(&self) -> Result<(), ManagementError> {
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
        if self
            .collections
            .iter()
            .any(|path| path.as_os_str().is_empty())
        {
            return Err(ManagementError::InvalidConfig(
                "empty collection index path".into(),
            ));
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
