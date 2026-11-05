//! Package registration and batch operations on the existing runtime owner.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use super::profiler::{ProfileContext, ProfileOutcome, ProfilePhase};
use crate::{AssemblyError, AssemblyRequest, Error, InstanceId, Kernel, Manifest, Operation};

mod config;
mod package;
mod policy;

pub use config::{KernelBuilder, LimitAllowance, LimitOverrides, RuntimeConfig, RuntimeInstance};
pub use package::{PackageId, PackageInfo};
pub use policy::BehaviorPolicy;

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
    #[error("requested runtime values differ from this Kernel; construct a new Kernel")]
    RequiresNewKernel,
    /// Successful registrations remain in an existing Kernel. On failed initial
    /// preparation the temporary Kernel is dropped, so reported IDs are unusable.
    #[error("package loading failed: {0}")]
    PackageLoadingFailed(Box<PackageLoadReport>),
    #[error("configuration limit {field} must be positive")]
    InvalidLimit { field: &'static str },
    #[error("host does not permit an override for {field}")]
    LimitNotAllowed { field: &'static str },
    /// Values use `unit`; time is reported in nanoseconds to preserve host precision.
    #[error("configuration limit {field} requests {requested} {unit}, maximum is {maximum} {unit}")]
    LimitExceeded {
        field: &'static str,
        requested: u128,
        maximum: u128,
        unit: &'static str,
    },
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

impl std::fmt::Display for PackageLoadReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} registered, {} failed",
            self.registered.len(),
            self.failures.len(),
        )?;
        for failure in &self.failures {
            write!(f, "; {}: {}", failure.directory.display(), failure.error)?;
        }
        Ok(())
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

impl Kernel {
    /// Directory registrations, sorted by package identity, not running instances.
    /// Raw byte installations do not appear in this view.
    pub fn packages(&self) -> Vec<PackageInfo> {
        let mut packages: Vec<_> = self
            .shared
            .state()
            .artifacts
            .iter()
            .filter_map(|(id, artifact)| {
                Some(PackageInfo {
                    directory: artifact.directory.clone()?,
                    manifest: artifact.manifest.clone(),
                    artifact: *id,
                })
            })
            .collect();
        packages.sort_by_cached_key(PackageInfo::identity);
        packages
    }

    /// Look up an exact directory-package identity without IO or guest execution.
    pub fn package(&self, identity: &PackageId) -> Option<PackageInfo> {
        self.shared
            .state()
            .artifacts
            .iter()
            .find_map(|(id, artifact)| {
                if artifact.manifest.id != identity.id
                    || artifact.manifest.version != identity.version
                {
                    return None;
                }
                Some(PackageInfo {
                    directory: artifact.directory.clone()?,
                    manifest: artifact.manifest.clone(),
                    artifact: *id,
                })
            })
    }

    /// Read `plugin.toml` and `plugin.wasm`, validate/compile, then register.
    ///
    /// This is synchronous IO/compilation and does not instantiate guest code.
    /// Identical directory-package identities are refused before reading/compiling
    /// the component. Raw `install` artifacts do not occupy these identities.
    /// Files are snapshots, with no atomicity across the two filesystem reads.
    pub fn register(
        &mut self, directory: impl AsRef<Path>,
    ) -> Result<PackageInfo, ManagementError> {
        self.register_profiled(directory.as_ref(), &self.shared.profile.clone())
    }

    fn register_profiled(
        &mut self, directory: &Path, profile: &ProfileContext,
    ) -> Result<PackageInfo, ManagementError> {
        profile.observe(ProfilePhase::PackageLoad, |context| {
            let directory = self.authorize_package_directory(directory.as_ref())?;
            let text = context.measure(ProfilePhase::ManifestRead, || {
                package::read_text(&directory.join("plugin.toml"))
            })?;
            let manifest =
                context.measure(ProfilePhase::ManifestValidate, || Manifest::parse(&text))?;
            let identity = PackageId {
                id: manifest.id.clone(),
                version: manifest.version.clone(),
            };
            if self.package(&identity).is_some() {
                return Err(ManagementError::DuplicatePackage(identity));
            }
            let bytes = context.measure(ProfilePhase::ComponentRead, || {
                package::read_bytes(
                    &directory.join("plugin.wasm"),
                    self.shared.limits.max_component_bytes,
                )
            })?;
            let artifact = self.install_with_directory(
                manifest.clone(),
                &bytes,
                Some(directory.clone()),
                context,
            )?;
            Ok(PackageInfo {
                directory,
                manifest,
                artifact,
            })
        })
    }

    /// Attempt every directory independently, retaining successes and failures.
    ///
    /// This operation has no activation preconditions and never starts instances.
    /// It performs synchronous IO/compilation, not an atomic transaction; no files
    /// are written. Inspect the report before deciding whether to enable anything.
    pub fn load_packages(
        &mut self, directories: impl IntoIterator<Item = impl AsRef<Path>>,
    ) -> PackageLoadReport {
        let mut report = PackageLoadReport {
            registered: Vec::new(),
            failures: Vec::new(),
        };
        for directory in directories {
            let directory = directory.as_ref();
            match self.register(directory) {
                Ok(info) => report.registered.push(info),
                Err(error) => report.failures.push(PackageLoadFailure {
                    directory: directory.to_owned(),
                    error,
                }),
            }
        }
        report
    }

    /// Apply runtime choices to this existing owner and submit, but do not drive.
    ///
    /// Explicit parameter changes require a new Kernel and fail before package IO.
    /// Omitted parameters keep this Kernel's values. Registrations can partially
    /// succeed; a load report is returned on failure and no activation is submitted.
    /// The same directory reuses its registered snapshot, never hot-reloads it.
    pub fn configure(
        &mut self, config: RuntimeConfig,
    ) -> Result<Operation<EnabledPlugins>, ManagementError> {
        self.configure_profiled(config, &self.shared.profile.clone())
    }

    fn configure_profiled(
        &mut self, config: RuntimeConfig, profile: &ProfileContext,
    ) -> Result<Operation<EnabledPlugins>, ManagementError> {
        profile.observe(ProfilePhase::Configure, |context| {
            config.validate()?;
            let effective =
                config.resolve_limits_with(&self.shared.limits, self.shared.allowance.as_ref())?;
            if effective != self.shared.limits {
                return Err(ManagementError::RequiresNewKernel);
            }
            let loaded = self.load_configuration_packages(&config.packages, context);
            if !loaded.is_success() {
                return Err(ManagementError::PackageLoadingFailed(Box::new(loaded)));
            }
            if config.roots.is_empty() {
                return Ok(self.enqueue_activation(
                    Vec::new(),
                    |_| EnabledPlugins {
                        instances: BTreeMap::new(),
                        stop_order: Vec::new(),
                        reused: Vec::new(),
                    },
                    context,
                )?);
            }
            let request = config.assembly_request(self)?;
            self.enqueue_assembly_profiled(request, context)
        })
    }

    fn load_configuration_packages(
        &mut self, directories: &[PathBuf], profile: &ProfileContext,
    ) -> PackageLoadReport {
        let mut report = PackageLoadReport {
            registered: Vec::new(),
            failures: Vec::new(),
        };
        for directory in directories {
            let result = (|| {
                let absolute = self.authorize_package_directory(directory)?;
                let registered = self
                    .shared
                    .state()
                    .artifacts
                    .iter()
                    .find_map(|(id, artifact)| {
                        (artifact.directory.as_ref() == Some(&absolute)).then(|| PackageInfo {
                            directory: absolute.clone(),
                            manifest: artifact.manifest.clone(),
                            artifact: *id,
                        })
                    });
                match registered {
                    Some(registered) => {
                        let reused = profile.begin(ProfilePhase::PackageLoad);
                        reused.artifact(registered.artifact);
                        reused.finish(ProfileOutcome::Reused);
                        Ok(registered)
                    }
                    None => self.register_profiled(&absolute, profile),
                }
            })();
            match result {
                Ok(package) => report.registered.push(package),
                Err(error) => report.failures.push(PackageLoadFailure {
                    directory: directory.clone(),
                    error,
                }),
            }
        }
        report
    }

    fn enqueue_assembly(
        &mut self, request: AssemblyRequest,
    ) -> Result<Operation<EnabledPlugins>, ManagementError> {
        self.enqueue_assembly_profiled(request, &self.shared.profile.clone())
    }

    fn enqueue_assembly_profiled(
        &mut self, request: AssemblyRequest, profile: &ProfileContext,
    ) -> Result<Operation<EnabledPlugins>, ManagementError> {
        profile.observe(ProfilePhase::EnableSubmit, |context| {
            let plan = self.assemble_profiled(request, context)?;
            let names: Vec<_> = plan.starts().iter().map(|spec| spec.name.clone()).collect();
            let order = plan.initialization_order().to_vec();
            let reused = plan.reused().to_vec();
            Ok(self.enqueue_activation(
                plan.into_specs(),
                move |ids| {
                    let instances: BTreeMap<_, _> = names.into_iter().zip(ids).collect();
                    let stop_order = order
                        .into_iter()
                        .rev()
                        .map(|name| {
                            let id = instances[&name];
                            (name, id)
                        })
                        .collect();
                    EnabledPlugins {
                        instances,
                        stop_order,
                        reused,
                    }
                },
                context,
            )?)
        })
    }

    /// Assemble and activate an authorized request, driving on this future's polls.
    /// This also progresses other queued work; it performs no package/config IO.
    ///
    /// Dropping this future after submission does not cancel activation. Continue
    /// driving this Kernel and recover IDs through snapshots; use `assemble` plus
    /// low-level `activate` for an explicit Operation/cancellation handle.
    pub async fn enable(
        &mut self, request: AssemblyRequest,
    ) -> Result<EnabledPlugins, ManagementError> {
        let operation = self.enqueue_assembly(request)?;
        self.drive().await;
        Ok(operation.wait().await?)
    }

    /// Attempt only this receipt's new IDs, in reverse initialization order.
    /// Continue after errors and report each result. Reused providers and external
    /// consumers are never stopped. Retrying is permitted, but an evicted history
    /// record yields UnknownInstance rather than a fabricated clean termination.
    /// Dropping this future leaves a submitted stop owned by the Kernel and does
    /// not submit the remaining stops; the receipt remains usable for retry.
    pub async fn stop_batch(&mut self, enabled: &EnabledPlugins) -> StopReport {
        let mut results = Vec::new();
        for (name, instance) in &enabled.stop_order {
            let result = match self.stop(*instance) {
                Ok(operation) => {
                    self.drive().await;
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
