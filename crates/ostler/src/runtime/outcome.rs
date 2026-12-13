use super::{BatchKey, InstanceId, RuntimeCreateError};
pub use crate::engine::backend::{Fault, FaultKind, GuestError};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CycleEdge {
    pub consumer: BatchKey,
    pub alias: Box<str>,
    pub provider: BatchKey,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("request rejected: {self:?}")]
pub enum Rejection {
    ReentrantHostAccess,
    InvalidDescriptor,
    AdmissionWaitFull,
    CommandTooLarge,
    Closing,
    DriverGone,
    DeadlineExceeded,
    InvalidTimeout,
    WrongRuntime,
    WrongEngine,
    Unavailable,
    NotRunning,
    InstanceLimit,
    InvalidLabel,
    InvalidBinding,
    MissingBinding,
    InvalidBatch,
    Cycle(Box<[CycleEdge]>),
    HasConsumers,
    UnknownCapability,
    UnknownMethod,
    PayloadTooLarge,
    QueueFull,
    IdExhausted,
}
pub type NotStartedReason = Rejection;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessFailure {
    ReentrantHostAccess,
    DriverGone,
}

#[derive(Debug, Clone)]
pub struct FaultSummary {
    pub id: InstanceId,
    pub fault: Fault,
    pub disposal_failure: Option<Fault>,
}

#[derive(Debug, Clone)]
pub enum ReturnedError {
    NativeApplication(Box<[u8]>),
    GuestReported(GuestError),
}

#[derive(Debug, Clone)]
pub struct CompletionFailure {
    pub(super) deadline_exceeded: bool,
    pub(super) output_limit: Option<OutputLimit>,
}
impl CompletionFailure {
    pub fn deadline_exceeded(&self) -> bool {
        self.deadline_exceeded
    }
    pub fn output_limit(&self) -> Option<OutputLimit> {
        self.output_limit
    }
}
#[derive(Clone, Copy, Debug)]
pub struct OutputLimit {
    pub limit: usize,
    pub observed: usize,
}

#[derive(Debug, thiserror::Error)]
#[error("call failed: {self:?}")]
pub enum CallError {
    NotStarted(Rejection),
    Returned(ReturnedError),
    AfterExecution(CompletionFailure),
    ExecutionFault(FaultSummary),
    OutcomeUnknown(AccessFailure),
}
#[derive(Debug, thiserror::Error)]
#[error("activation failed: {self:?}")]
pub enum StartError {
    NotStarted(Rejection),
    RolledBack {
        cause: StartCause,
        members: Box<[MemberTermination]>,
    },
    OutcomeUnknown(AccessFailure),
}
#[derive(Debug, Clone)]
pub enum StartCause {
    Instantiate(FaultSummary),
    Init(InstanceId, GuestError),
    ExecutionFault(InstanceId),
    DeadlineExceeded,
    Closing,
    ProviderUnavailable,
    OutputLimit(InstanceId, OutputLimit),
}
#[derive(Debug, thiserror::Error)]
#[error("operation failed: {self:?}")]
pub enum ManagementError {
    NotStarted(Rejection),
    OutcomeUnknown(AccessFailure),
}
pub type StopError = ManagementError;
pub type QueryError = ManagementError;

#[derive(Debug, Clone)]
pub struct StopReport {
    pub terminated: Box<[MemberTermination]>,
}
#[derive(Debug, Clone)]
pub struct ShutdownReport {
    pub terminated: Box<[MemberTermination]>,
    pub interrupted_activation: Option<StartCause>,
}
impl ShutdownReport {
    pub fn is_clean(&self) -> bool {
        self.terminated.iter().all(|m| {
            m.disposal_failure.is_none()
                && matches!(
                    m.cleanup,
                    CleanupOutcome::Completed | CleanupOutcome::NotRequired
                )
        })
    }
}
#[derive(Debug, Clone)]
pub struct MemberTermination {
    pub id: InstanceId,
    pub batch_key: Option<BatchKey>,
    pub reason: TerminationReason,
    pub cleanup: CleanupOutcome,
    pub disposal_failure: Option<Fault>,
}
#[derive(Debug, Clone)]
pub enum TerminationReason {
    Requested,
    ActivationRollback,
    Shutdown,
    ExecutionFault(FaultSummary),
}
#[derive(Debug, Clone)]
pub enum CleanupOutcome {
    Completed,
    Failed(CleanupFailure),
    NotRequired,
    UnsafeToInvoke,
}
#[derive(Debug, Clone)]
pub enum CleanupFailure {
    NativeApplication(Box<[u8]>),
    Fault(Fault),
    Returned(GuestError),
    AfterExecution(CompletionFailure),
    InvalidDeadline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("shutdown failed: {self:?}")]
pub enum ShutdownError {
    ReentrantHostAccess,
    OutcomeUnknown(AccessFailure),
    AlreadyClosed,
    ObserverLimit,
    DriverGone,
}

#[derive(Debug, Clone, thiserror::Error)]
#[error("driver invariant failed: {0}")]
pub struct DriverFailure(pub(super) &'static str);
pub type DriverOutcome = Result<Arc<ShutdownReport>, DriverFailure>;

#[derive(Debug, Clone)]
pub struct RunSuccess<T> {
    pub value: T,
    pub shutdown: Arc<ShutdownReport>,
}
#[derive(Debug, Clone)]
pub enum RunCleanupFailure {
    Report(Arc<ShutdownReport>),
    Driver(DriverFailure),
}
#[derive(Debug, Clone)]
pub enum RunError<T, E> {
    Create(RuntimeCreateError),
    Business {
        error: E,
        cleanup: DriverOutcome,
    },
    Cleanup {
        value: T,
        cleanup: RunCleanupFailure,
    },
    Interrupted {
        driver: DriverOutcome,
    },
}

macro_rules! submission_errors {
    ($($error:ty),+) => {$(
        impl From<Rejection> for $error {
            fn from(reason:Rejection)->Self { Self::NotStarted(reason) }
        }
        impl From<AccessFailure> for $error {
            fn from(reason:AccessFailure)->Self { Self::OutcomeUnknown(reason) }
        }
    )+};
}
submission_errors!(CallError, StartError, ManagementError);
