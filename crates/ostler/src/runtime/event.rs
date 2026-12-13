//! Fixed-size projections. Events never own backend resources, request data,
//! panic messages or full contracts. Durations include scheduling and I/O.
use super::*;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionKind {
    Instantiate,
    Init,
    Call,
    Stop,
    Dispose,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionOutcome {
    Success,
    ReturnedError,
    AfterExecution,
    Fault,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Start,
    Provide,
    Stop,
    Call,
    Lookup,
    Status,
    Snapshot,
    Dependency,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    RuntimeClosing,
    RuntimeClosed,
    RuntimeFatal,
    InstancePublished {
        id: InstanceId,
    },
    PhaseChanged {
        id: InstanceId,
        phase: InstanceStatus,
    },
    InstanceTerminated {
        id: InstanceId,
    },
    FaultDetected {
        id: InstanceId,
        execution: Option<u64>,
        kind: FaultKind,
    },
    RequestAccepted {
        operation: Operation,
        target: Option<InstanceId>,
    },
    RequestRejected {
        operation: Operation,
        target: Option<InstanceId>,
    },
    Dispatched {
        id: InstanceId,
        execution: u64,
        kind: ExecutionKind,
        parent: Option<u64>,
        queued: Duration,
    },
    ExecutionFinished {
        id: InstanceId,
        execution: u64,
        kind: ExecutionKind,
        elapsed: Duration,
        outcome: ExecutionOutcome,
    },
}

impl EventKind {
    pub(super) fn detailed(&self) -> bool {
        matches!(
            self,
            Self::RequestAccepted { .. }
                | Self::RequestRejected { .. }
                | Self::Dispatched { .. }
                | Self::ExecutionFinished { .. }
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionSummary {
    Pending,
    Idle,
    Active { id: u64, kind: ExecutionKind },
    Absent,
}

/// Admission counters include reservations and the snapshot query itself.
/// Instances include residual work that no longer has a queryable handle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UsageSnapshot {
    pub instances: usize,
    pub external_requests: usize,
    pub external_request_bytes: usize,
    pub external_calls: usize,
    pub external_call_bytes: usize,
    pub active_work: usize,
    pub internal_requests: usize,
    pub pending_roots: usize,
}
