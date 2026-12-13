//! Reports compose these Debug implementations, including through thiserror's
//! Display. Opaque payloads and panic diagnostics stay available by field only.
use super::*;
use std::fmt::{self, Debug, Formatter};

fn guest_kind(error: &GuestError) -> &'static str {
    match error {
        GuestError::UnknownImport => "UnknownImport",
        GuestError::NotBound => "NotBound",
        GuestError::MethodDenied => "MethodDenied",
        GuestError::Unavailable => "Unavailable",
        GuestError::DeadlineExceeded => "DeadlineExceeded",
        GuestError::BudgetExhausted => "BudgetExhausted",
        GuestError::PayloadTooLarge => "PayloadTooLarge",
        GuestError::ProviderFault => "ProviderFault",
        GuestError::Application(_) => "Application(..)",
    }
}

impl Debug for ReturnedError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::NativeApplication(_) => f.write_str("NativeApplication(..)"),
            Self::GuestReported(error) => write!(f, "GuestReported({})", guest_kind(error)),
        }
    }
}

impl Debug for StartCause {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Instantiate(summary) => f.debug_tuple("Instantiate").field(summary).finish(),
            Self::Init(id, error) => write!(f, "Init({id:?}, {})", guest_kind(error)),
            Self::ExecutionFault(id) => f.debug_tuple("ExecutionFault").field(id).finish(),
            Self::DeadlineExceeded => f.write_str("DeadlineExceeded"),
            Self::Closing => f.write_str("Closing"),
            Self::ProviderUnavailable { member, provider } => f
                .debug_struct("ProviderUnavailable")
                .field("member", member)
                .field("provider", provider)
                .finish(),
            Self::AfterExecution(id, kind, failure) => f
                .debug_tuple("AfterExecution")
                .field(id)
                .field(kind)
                .field(failure)
                .finish(),
        }
    }
}

impl Debug for CleanupFailure {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::NativeApplication(_) => f.write_str("NativeApplication(..)"),
            Self::Fault(fault) => f.debug_tuple("Fault").field(fault).finish(),
            Self::Returned(error) => write!(f, "Returned({})", guest_kind(error)),
            Self::AfterExecution(failure) => {
                f.debug_tuple("AfterExecution").field(failure).finish()
            }
            Self::InvalidDeadline => f.write_str("InvalidDeadline"),
        }
    }
}

impl Debug for FaultSummary {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("FaultSummary")
            .field("id", &self.id)
            .field("execution", &self.execution)
            .field("kind", &self.kind)
            .field("entry", &self.entry)
            .field("fault", &self.fault.kind)
            .field(
                "disposal_failure",
                &self.disposal_failure.as_ref().map(|fault| fault.kind),
            )
            .finish()
    }
}

impl Debug for MemberTermination {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemberTermination")
            .field("id", &self.id)
            .field("batch_key", &self.batch_key)
            .field("reason", &self.reason)
            .field("cleanup", &self.cleanup)
            .field(
                "disposal_failure",
                &self.disposal_failure.as_ref().map(|fault| fault.kind),
            )
            .finish()
    }
}

impl<T> Debug for RunSuccess<T> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunSuccess")
            .field("shutdown", &self.shutdown)
            .finish_non_exhaustive()
    }
}

impl<T, E> Debug for RunError<T, E> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Create(error) => f.debug_tuple("Create").field(error).finish(),
            Self::Business { cleanup, .. } => f
                .debug_struct("Business")
                .field("cleanup", cleanup)
                .finish_non_exhaustive(),
            Self::Cleanup { cleanup, .. } => f
                .debug_struct("Cleanup")
                .field("cleanup", cleanup)
                .finish_non_exhaustive(),
            Self::Interrupted { driver } => f
                .debug_struct("Interrupted")
                .field("driver", driver)
                .finish(),
        }
    }
}
