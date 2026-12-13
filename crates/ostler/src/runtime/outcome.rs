use super::{BatchKey, InstanceId, RuntimeCreateError};
pub use crate::engine::backend::{Fault, FaultKind, GuestError};
use std::sync::Arc;

mod format;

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
    CommandWeightOverflow,
    CapacityUnavailable,
    CallLimit(LimitViolation),
    AdmissionWaitFull(LimitViolation),
    CommandTooLarge(LimitViolation),
    Closing,
    DriverGone,
    DeadlineExceeded,
    InvalidTimeout,
    WrongRuntime,
    WrongEngine,
    Unavailable,
    NotRunning,
    InstanceLimit(LimitViolation),
    InvalidLabel,
    SpecificationLimit(LimitViolation),
    InvalidBinding,
    MissingBinding,
    InvalidBatch,
    Cycle(Box<[CycleEdge]>),
    HasConsumers,
    UnknownCapability,
    UnknownMethod,
    PayloadTooLarge(LimitViolation),
    QueueFull(LimitViolation),
    IdExhausted,
}
pub type NotStartedReason = Rejection;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessFailure {
    ReentrantHostAccess,
    DriverGone,
}

/// Evidence of business entry, independent of technical dispatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryStatus {
    NotEntered,
    Entered,
    Unknown,
}

#[derive(Clone)]
pub struct FaultSummary {
    pub id: InstanceId,
    pub execution: u64,
    pub kind: super::ExecutionKind,
    pub entry: EntryStatus,
    pub fault: Fault,
    pub disposal_failure: Option<Fault>,
}

#[derive(Clone)]
pub enum ReturnedError {
    NativeApplication(Box<[u8]>),
    GuestReported(GuestError),
}

#[derive(Debug, Clone)]
pub struct CompletionFailure {
    pub(super) deadline_exceeded: bool,
    pub(super) output_limit: Option<LimitViolation>,
}
impl CompletionFailure {
    pub fn deadline_exceeded(&self) -> bool {
        self.deadline_exceeded
    }
    pub fn output_limit(&self) -> Option<LimitViolation> {
        self.output_limit
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitResource {
    Instances,
    BatchMembers,
    StopTargets,
    LabelBytes,
    BatchKeyBytes,
    PendingRoots,
    AdmissionWaiters,
    InputBytes,
    OutputBytes,
    CommandBytes,
    ExternalCallBytes,
    ExternalCalls,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObservedAmount {
    Exact(u64),
    AtLeast(u64),
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LimitViolation {
    pub resource: LimitResource,
    pub limit: u64,
    pub observed: ObservedAmount,
}

impl LimitResource {
    pub(super) fn check_spec(self, limit: usize, observed: usize) -> Result<(), Rejection> {
        if observed > limit {
            return Err(Rejection::SpecificationLimit(
                self.violation(limit, observed),
            ));
        }
        Ok(())
    }

    pub(super) fn violation(self, limit: usize, observed: usize) -> LimitViolation {
        // All supported Rust targets have pointer widths of at most 64 bits.
        // Use checked conversion so a wider target cannot silently truncate.
        LimitViolation {
            resource: self,
            limit: limit.try_into().expect("validated native limit fits u64"),
            observed: u64::try_from(observed)
                .map(ObservedAmount::Exact)
                .unwrap_or(ObservedAmount::AtLeast(u64::MAX)),
        }
    }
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
#[derive(Clone)]
pub enum StartCause {
    Instantiate(Box<FaultSummary>),
    Init(InstanceId, GuestError),
    ExecutionFault(InstanceId),
    DeadlineExceeded,
    Closing,
    ProviderUnavailable {
        member: InstanceId,
        provider: InstanceId,
    },
    AfterExecution(InstanceId, super::ExecutionKind, CompletionFailure),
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
    /// A technical failure was detected after the Driver entered Closing.
    pub fault_during_shutdown: bool,
}
impl ShutdownReport {
    pub fn is_clean(&self) -> bool {
        !self.fault_during_shutdown
            && self.terminated.iter().all(|m| {
                m.disposal_failure.is_none()
                    && matches!(
                        m.cleanup,
                        CleanupOutcome::Completed | CleanupOutcome::NotRequired
                    )
            })
    }
}
#[derive(Clone)]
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
#[derive(Clone)]
pub enum CleanupFailure {
    NativeApplication(Box<[u8]>),
    Fault(FaultSummary),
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

#[derive(Clone)]
pub struct RunSuccess<T> {
    pub value: T,
    pub shutdown: Arc<ShutdownReport>,
}
#[derive(Debug, Clone)]
pub enum RunCleanupFailure {
    Report(Arc<ShutdownReport>),
    Driver(DriverFailure),
}
#[derive(Clone)]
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
