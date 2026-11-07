//! Errors callers can distinguish without parsing runtime diagnostics.

use crate::InstanceId;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FaultKind {
    Trap,
    ExecutionBudget,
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
    #[error("component ABI mismatch: {0}")]
    Abi(String),
    #[error("runtime error: {0}")]
    Runtime(String),
    #[error("unknown artifact")]
    UnknownArtifact,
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
    #[error("activation failed: {cause}; cleanup failures: {cleanup:?}")]
    ActivationFailed {
        cause: Box<Error>,
        cleanup: Vec<Error>,
    },
}
