//! Native leaf providers. Only synchronous segments of provider code run with
//! a callback marker, including when a pending work item is forcibly dropped.
use super::{InstanceId, Label, RuntimeId};
use crate::engine::backend::{Fault, FaultKind, Invocation};
use crate::{CapabilityId, PluginDescriptor};
use std::{
    any::Any,
    cell::RefCell,
    fmt,
    future::{Future, poll_fn},
    panic::{AssertUnwindSafe, catch_unwind},
    pin::Pin,
    task::Poll,
    time::Instant,
};

pub type ProviderFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
/// Errors are opaque application data, never trusted runtime faults.
pub type ProviderResult<T> = Result<T, Vec<u8>>;

/// A trusted leaf service. Construction, polling and destruction must be short
/// and nonblocking. Never retain a controlling handle to the owning runtime
/// or wait for it, directly or through other tasks.
///
/// Before returning, finish external work that needs exclusive resources or
/// transfer them to an independently synchronized owner. Driver drop can
/// destroy a pending future and its provider without calling asynchronous stop.
pub trait HostProvider: Send + 'static {
    fn call<'a>(
        &'a mut self, request: ProviderRequest<'a>,
    ) -> ProviderFuture<'a, ProviderResult<Vec<u8>>>;

    fn stop(&mut self, _context: StopContext) -> ProviderFuture<'_, ProviderResult<()>> {
        Box::pin(async { Ok(()) })
    }
}

/// Immediate caller selected by the driver, independent of payload contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caller {
    Host,
    Instance(InstanceId),
}

pub struct ProviderRequest<'a> {
    pub capability: &'a CapabilityId,
    pub method: &'a str,
    pub payload: &'a [u8],
    pub caller: Caller,
    /// Absolute deadline inherited from the call scope.
    pub deadline: Instant,
}

pub struct StopContext {
    /// Fresh cleanup deadline for this stop attempt.
    pub deadline: Instant,
}

/// Host-owned input to Runtime::provide, also returned on known rejection.
pub struct ProviderSpec {
    pub(super) descriptor: Box<PluginDescriptor>,
    pub(super) label: Option<Label>,
    provider: Box<dyn HostProvider>,
}

impl ProviderSpec {
    pub fn new(descriptor: PluginDescriptor, provider: impl HostProvider) -> Self {
        Self::boxed(descriptor, Box::new(provider))
    }

    pub fn boxed(descriptor: PluginDescriptor, provider: Box<dyn HostProvider>) -> Self {
        Self {
            descriptor: Box::new(descriptor),
            label: None,
            provider,
        }
    }

    pub fn label(mut self, label: Label) -> Self {
        self.label = Some(label);
        self
    }

    pub fn into_parts(self) -> (PluginDescriptor, Option<Label>, Box<dyn HostProvider>) {
        (*self.descriptor, self.label, self.provider)
    }
}

impl fmt::Debug for ProviderSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderSpec").finish_non_exhaustive()
    }
}

thread_local! {
    static CALLBACKS: RefCell<Vec<RuntimeId>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn reentrant(id: RuntimeId) -> bool {
    // During thread-local teardown the stack may already be unavailable.
    CALLBACKS
        .try_with(|stack| stack.borrow().contains(&id))
        .unwrap_or(true)
}

struct Marker;

impl Drop for Marker {
    fn drop(&mut self) {
        CALLBACKS.with_borrow_mut(|stack| {
            stack.pop();
        });
    }
}

#[derive(Clone)]
struct Boundary {
    // An unread rejection may be dropped by a different thread. A weak
    // reference can notify its Driver without retaining the transport queue.
    port: std::sync::Weak<super::Port>,
    id: RuntimeId,
    limit: usize,
}

impl Boundary {
    fn run<T>(&self, segment: impl FnOnce() -> T) -> Result<T, Fault> {
        let _marker = CALLBACKS.try_with(|stack| {
            stack.borrow_mut().push(self.id);
            Marker
        });
        catch_unwind(AssertUnwindSafe(segment)).map_err(|payload| self.panic_fault(payload))
    }

    fn panic_fault(&self, payload: Box<dyn Any + Send>) -> Fault {
        let message = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&str>().copied())
            .unwrap_or("native provider panicked");
        // Bound the copy itself, even for an arbitrarily large panic string.
        let fault = Fault {
            kind: FaultKind::NativePanic,
            future_drop_failure: None,
            future_drop_truncated: false,
            message: message[..message.floor_char_boundary(self.limit)].into(),
            truncated: message.len() > self.limit,
        };
        if let Err(second) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
            // Record fatal before executing another destructor. It may race
            // with shutdown or run arbitrary host code on the receiving thread.
            if let Some(port) = self.port.upgrade() {
                port.fail_disposal();
            }
            // A recursively panicking destructor is fatal. Bound cleanup to
            // one more attempt rather than recursively dropping panic payloads.
            if let Err(last) = catch_unwind(AssertUnwindSafe(|| drop(second))) {
                std::mem::forget(last);
            }
            return Fault::new(
                FaultKind::InternalFailure,
                "panic payload drop failed",
                self.limit,
            );
        }
        fault
    }
}

/// Both the actual provider and its borrowing future need the same protected
/// drop path, even if the driver disappears between polls.
struct Guarded<T> {
    boundary: Boundary,
    value: Option<T>,
}

impl<T> Guarded<T> {
    fn release(&mut self) -> Result<(), Fault> {
        if let Some(value) = self.value.take() {
            self.boundary.run(|| drop(value))?;
        }
        Ok(())
    }
}

impl<T> Drop for Guarded<T> {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

impl<T> Guarded<ProviderFuture<'_, T>> {
    async fn complete(mut self) -> Result<T, Fault> {
        let future = self.value.as_mut().expect("live provider future");
        let result = poll_fn(|cx| match self.boundary.run(|| future.as_mut().poll(cx)) {
            Ok(poll) => poll.map(Ok),
            Err(fault) => Poll::Ready(Err(fault)),
        })
        .await;
        // Ready alone does not establish safety. Preserve a fatal poll fault
        // even if the subsequent destructor also unwinds.
        match (result, self.release()) {
            (result, Ok(())) => result,
            (_, Err(f)) if f.kind == FaultKind::InternalFailure => Err(f),
            (Err(mut primary), Err(drop_fault)) => {
                primary.future_drop_truncated = drop_fault.truncated;
                primary.future_drop_failure = Some(drop_fault.message);
                Err(primary)
            }
            (Ok(_), Err(f)) => Err(f),
        }
    }
}

pub(super) struct Native(Guarded<Box<dyn HostProvider>>);

impl Native {
    pub(super) fn new(port: &std::sync::Arc<super::Port>, provider: Box<dyn HostProvider>) -> Self {
        Self(Guarded {
            boundary: Boundary {
                port: std::sync::Arc::downgrade(port),
                id: port.id,
                limit: port.config.limits.max_diagnostic_message_bytes,
            },
            value: Some(provider),
        })
    }

    pub(super) fn into_provider(mut self) -> Box<dyn HostProvider> {
        self.0.value.take().expect("live provider")
    }

    pub(super) fn dispose(mut self) -> Option<Fault> {
        self.0.release().err()
    }

    pub(super) async fn invoke(
        &mut self, op: &Invocation, caller: Caller, deadline: Instant,
    ) -> Result<ProviderResult<Vec<u8>>, Fault> {
        let boundary = self.0.boundary.clone();
        let provider = self.0.value.as_mut().expect("live provider");
        match op {
            Invocation::Call {
                capability,
                method,
                payload,
            } => {
                let request = ProviderRequest {
                    capability,
                    method,
                    payload,
                    caller,
                    deadline,
                };
                let future = boundary.run(move || provider.call(request))?;
                Guarded {
                    boundary,
                    value: Some(future),
                }
                .complete()
                .await
            }
            Invocation::Stop => {
                let future = boundary.run(move || provider.stop(StopContext { deadline }))?;
                let result = Guarded {
                    boundary,
                    value: Some(future),
                }
                .complete()
                .await?;
                Ok(result.map(|()| Vec::new()))
            }
            Invocation::Init => Err(Fault::new(
                FaultKind::InternalFailure,
                "native provider cannot be initialized",
                boundary.limit,
            )),
        }
    }
}
