//! Static directory packages and host-configured orchestration over one kernel.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use crate::{
    AssemblyError, AssemblyPlan, AssemblyRequest, BindingTarget, Error, InstanceId, InstanceSpec,
    Kernel, Manifest, Phase,
};

mod config;
mod package;

pub use config::{RuntimeConfig, RuntimeInstance};
pub use package::{PackageId, PackageInfo};

#[derive(Debug, thiserror::Error)]
pub enum ManagementError {
    #[error("cannot read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("not a regular file: {0}")]
    NotRegularFile(PathBuf),
    /// `actual` is the observed limit+1 prefix, not the complete file size.
    #[error("{path} exceeds {limit} bytes (observed at least {actual})")]
    TooLarge {
        path: PathBuf,
        limit: usize,
        actual: usize,
    },
    #[error("not UTF-8: {path}")]
    Utf8 {
        path: PathBuf,
        #[source]
        source: std::string::FromUtf8Error,
    },
    #[error("invalid runtime configuration: {0}")]
    ConfigSyntax(#[source] Box<toml::de::Error>),
    #[error("invalid runtime configuration: {0}")]
    InvalidConfig(String),
    #[error("package already registered: {0:?}")]
    DuplicatePackage(PackageId),
    #[error("package not registered for {instance}: {package:?}")]
    UnknownPackage {
        instance: String,
        package: PackageId,
    },
    #[error("unknown existing instance name: {0}")]
    UnknownExisting(String),
    #[error("existing instance is not Running: {0}")]
    ExistingNotRunning(String),
    #[error("binding target {target} is not authorized for {instance}.{alias}")]
    TargetNotAllowed {
        instance: String,
        alias: String,
        target: String,
    },
    #[error(transparent)]
    Assembly(#[from] AssemblyError),
    #[error(transparent)]
    Kernel(#[from] Error),
}

#[derive(Debug)]
pub struct PackageLoadFailure {
    pub directory: PathBuf,
    pub error: ManagementError,
}

/// Every path is attempted. Successes remain registered even if another fails.
#[derive(Debug)]
#[must_use = "inspect failures before enabling plugins"]
pub struct PackageLoadReport {
    pub registered: Vec<PackageInfo>,
    pub failures: Vec<PackageLoadFailure>,
}

impl PackageLoadReport {
    pub fn is_success(&self) -> bool {
        self.failures.is_empty()
    }
}

/// Receipt for one successful activation, not a second owner of guest resources.
/// Dropping it does not stop anything. IDs remain scoped to their original Kernel.
#[derive(Debug)]
#[must_use = "explicitly stop new instances when finished"]
pub struct EnabledPlugins {
    instances: BTreeMap<String, InstanceId>,
    stop_order: Vec<(String, InstanceId)>,
    reused: Vec<InstanceId>,
}

impl EnabledPlugins {
    pub fn instances(&self) -> &BTreeMap<String, InstanceId> {
        &self.instances
    }

    pub fn instance(&self, name: &str) -> Option<InstanceId> {
        self.instances.get(name).copied()
    }

    pub fn reused(&self) -> &[InstanceId] {
        &self.reused
    }
}

#[derive(Debug)]
pub struct InstanceStopResult {
    pub name: String,
    pub instance: InstanceId,
    pub result: crate::Result<()>,
}

/// Per-attempt outcomes in reverse initialization order; no implicit cascading.
#[derive(Debug)]
#[must_use = "inspect partial stop failures; a provider may still be running"]
pub struct StopReport {
    pub results: Vec<InstanceStopResult>,
}

impl StopReport {
    pub fn is_success(&self) -> bool {
        self.results.iter().all(|entry| entry.result.is_ok())
    }
}

/// An optional embedding layer. The Kernel remains the only runtime-state owner.
///
/// Register/config IO and component compilation are synchronous. This layer does
/// not copy packages, persist an installation database, discover adjacent paths,
/// run a background executor, or grant guest permissions. It has no Drop cleanup.
#[derive(Debug)]
pub struct PluginManager {
    kernel: Kernel,
    packages: BTreeMap<PackageId, PackageInfo>,
}

impl PluginManager {
    pub fn new(kernel: Kernel) -> Self {
        Self {
            kernel,
            packages: BTreeMap::new(),
        }
    }

    pub fn kernel(&self) -> &Kernel {
        &self.kernel
    }

    /// Low-level admission and host-driven poll/drive remain available. Mutations
    /// are rechecked by planning/activation. Replacing this Kernel invalidates the
    /// catalog's ArtifactIds; use `into_kernel` to intentionally leave this layer.
    pub fn kernel_mut(&mut self) -> &mut Kernel {
        &mut self.kernel
    }

    pub fn into_kernel(self) -> Kernel {
        self.kernel
    }

    /// Registered descriptions, not active-instance or readiness information.
    pub fn packages(&self) -> Vec<PackageInfo> {
        self.packages.values().cloned().collect()
    }

    /// Read `plugin.toml` and `plugin.wasm`, validate/compile, then register.
    ///
    /// Does not instantiate or call guest code. Names/versions come only from
    /// the manifest; different versions coexist, identical identities are refused.
    /// Files are snapshots, with no atomicity across the two filesystem reads.
    pub fn register(
        &mut self, directory: impl AsRef<Path>,
    ) -> Result<PackageInfo, ManagementError> {
        let directory = directory.as_ref();
        let manifest = Manifest::parse(&package::read_text(&directory.join("plugin.toml"))?)?;
        let identity = PackageId {
            id: manifest.id.clone(),
            version: manifest.version.clone(),
        };
        if self.packages.contains_key(&identity) {
            return Err(ManagementError::DuplicatePackage(identity));
        }
        let bytes = package::read_bytes(
            &directory.join("plugin.wasm"),
            self.kernel.component_size_limit(),
        )?;
        let artifact = self.kernel.install(manifest.clone(), &bytes)?;
        let info = PackageInfo {
            directory: directory.to_owned(),
            manifest,
            artifact,
        };
        self.packages.insert(identity, info.clone());
        Ok(info)
    }

    /// Validate the policy shape first, then attempt every listed path independently.
    /// No successes are rolled back on failure, and no files are written.
    pub fn load_packages(
        &mut self, config: &RuntimeConfig,
    ) -> Result<PackageLoadReport, ManagementError> {
        config.validate()?;
        let mut report = PackageLoadReport {
            registered: Vec::new(),
            failures: Vec::new(),
        };
        for directory in &config.packages {
            match self.register(directory) {
                Ok(info) => report.registered.push(info),
                Err(error) => report.failures.push(PackageLoadFailure {
                    directory: directory.clone(),
                    error,
                }),
            }
        }
        Ok(report)
    }

    /// Pure host-policy translation and existing assembler validation. Registered
    /// but unlisted packages never become candidates. No ID allocation or guest IO.
    /// The result is a snapshot, not an instance or provider reservation.
    pub fn plan(&self, config: &RuntimeConfig) -> Result<AssemblyPlan, ManagementError> {
        config.validate()?;
        let snapshots = self.kernel.instances();
        let mut existing = BTreeMap::new();
        let mut request = AssemblyRequest::new(config.roots.clone());
        for name in &config.allow_existing {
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
        for instance in &config.instances {
            let registered = self.packages.get(&instance.package).ok_or_else(|| {
                ManagementError::UnknownPackage {
                    instance: instance.name.clone(),
                    package: instance.package.clone(),
                }
            })?;
            let mut spec = InstanceSpec::new(&instance.name, registered.artifact);
            for (alias, target) in &instance.bindings {
                let binding = if config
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
        Ok(self.kernel.assemble(request)?)
    }

    /// Plan and activate, driving the underlying Kernel on this future's polls.
    /// This also progresses other queued kernel work. No package IO happens here.
    ///
    /// Dropping this future after submission does not cancel activation. Continue
    /// driving the Kernel and recover instance IDs through its snapshots; use
    /// `plan` + low-level `activate` for an explicit Operation/cancellation handle.
    pub async fn enable(
        &mut self, config: &RuntimeConfig,
    ) -> Result<EnabledPlugins, ManagementError> {
        let plan = self.plan(config)?;
        let names: Vec<_> = plan.starts().iter().map(|spec| spec.name.clone()).collect();
        let order = plan.initialization_order().to_vec();
        let reused = plan.reused().to_vec();
        let operation = self.kernel.activate(plan.into_specs())?;
        self.kernel.drive().await;
        let ids = operation.wait().await?;
        let instances: BTreeMap<_, _> = names.into_iter().zip(ids).collect();
        let stop_order = order
            .into_iter()
            .rev()
            .map(|name| {
                let id = instances[&name];
                (name, id)
            })
            .collect();
        Ok(EnabledPlugins {
            instances,
            stop_order,
            reused,
        })
    }

    /// Attempt only this receipt's new IDs, in reverse initialization order.
    /// Continue after errors and report each result. Reused providers and external
    /// consumers are never stopped. Retrying is permitted, but an evicted history
    /// record yields UnknownInstance rather than a fabricated clean termination.
    /// Dropping this future leaves a submitted stop owned by the Kernel and does
    /// not submit the remaining stops; the receipt remains usable for retry.
    pub async fn stop(&mut self, enabled: &EnabledPlugins) -> StopReport {
        let mut results = Vec::new();
        for (name, instance) in &enabled.stop_order {
            let result = match self.kernel.stop(*instance) {
                Ok(operation) => {
                    self.kernel.drive().await;
                    operation.wait().await
                }
                Err(error) => Err(error),
            };
            results.push(InstanceStopResult {
                name: name.clone(),
                instance: *instance,
                result,
            });
        }
        StopReport { results }
    }
}
