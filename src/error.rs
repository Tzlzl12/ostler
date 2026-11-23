//! Errors callers can distinguish without parsing runtime diagnostics.

use std::path::PathBuf;

use crate::{ArtifactId, AssemblyError, InstanceId, PackageId, PackageLoadReport};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FaultKind {
    Trap,
    ExecutionBudget,
}

/// Identifies this incarnation even after its runtime snapshot is evicted.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActivationInstance {
    pub id: InstanceId,
    pub name: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ActivationSite {
    Instantiate(ActivationInstance),
    Init(ActivationInstance),
    /// The batch could not be published; no single instance is blamed.
    Publish,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CleanupFailure {
    pub instance: ActivationInstance,
    pub error: Error,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum Error {
    #[error("invalid limits: {0}")]
    InvalidLimits(String),
    #[error("invalid behavior policy: {0}")]
    InvalidPolicy(String),
    #[error("host denied {behavior} ({target:?})")]
    BehaviorDenied {
        behavior: &'static str,
        target: Option<String>,
    },
    #[error("invalid manifest: {0}")]
    InvalidManifest(String),
    /// The engine could not compile the input as a component.
    #[error("component compilation failed: {0}")]
    ComponentCompile(String),
    /// A compiled component's imports or exports do not match the host interface.
    #[error("component ABI mismatch: {0}")]
    ComponentAbiMismatch(String),
    #[error("runtime error: {0}")]
    Runtime(String),
    #[error("unknown artifact")]
    UnknownArtifact,
    #[error("artifact {artifact:?} is still in use by {instances:?}")]
    ArtifactInUse {
        artifact: ArtifactId,
        instances: Vec<InstanceId>,
    },
    #[error("unknown instance")]
    UnknownInstance,
    #[error("instance name already active: {0}")]
    DuplicateInstance(String),
    #[error("missing binding {alias} for {instance}")]
    MissingDependency { instance: String, alias: String },
    #[error("current entry binding is unavailable: {0}")]
    NotBound(String),
    #[error("unknown command {method} for capability {capability}")]
    UnknownCommand { capability: String, method: String },
    #[error("incompatible capability: {0}")]
    Incompatible(String),
    #[error("dependency cycle: {0:?}")]
    Cycle(Vec<String>),
    #[error("provider still has consumers: {0:?}")]
    HasConsumers(Vec<InstanceId>),
    #[error("instance is not externally ready")]
    NotReady,
    #[error("capability has been revoked")]
    Revoked,
    #[error("target is busy")]
    Busy,
    #[error("same-chain reentry is forbidden")]
    Reentrant,
    #[error("root queue is full")]
    QueueFull,
    #[error("payload exceeds {limit} bytes (got {actual})")]
    PayloadTooLarge { limit: usize, actual: usize },
    #[error("callee rejected the message size; remote sizes are unavailable")]
    RemotePayloadTooLarge,
    #[error("resource limit exceeded: {0}")]
    ResourceLimit(String),
    #[error("operation cancelled before execution")]
    Cancelled,
    #[error("call deadline exceeded; side effects may have occurred")]
    DeadlineExceeded,
    #[error("operation owner was dropped")]
    DriverDropped,
    #[error("business operation failed")]
    Application(Vec<u8>),
    #[error("instance {instance:?} faulted ({kind:?}): {message}")]
    Fault {
        instance: InstanceId,
        kind: FaultKind,
        message: String,
    },
    #[error("activation failed at {at:?}: {cause}; cleanup failures: {cleanup:?}")]
    ActivationFailed {
        at: ActivationSite,
        #[source]
        cause: Box<Error>,
        /// Failed cleanups only, in rollback attempt order.
        cleanup: Vec<CleanupFailure>,
    },
}

impl Error {
    pub(crate) fn execution_fault(instance: InstanceId, kind: FaultKind, mut message: String) -> Self {
        // Bound diagnostics retained in instance history without splitting UTF-8.
        message.truncate(message.floor_char_boundary(1024));
        Self::Fault { instance, kind, message }
    }
}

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
    #[error("activation preparation failed: {cause}; package preparation: {report}")]
    PreparationFailed {
        #[source]
        cause: Box<ManagementError>,
        report: Box<PackageLoadReport>,
    },
    #[error(transparent)]
    Collection(#[from] crate::CollectionError),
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
    #[error("package identity refers to different content: {package:?}")]
    PackageContentConflict { package: PackageId },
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
