//! Bounded external transport. Only Runtime carries a liveness token.
use super::admission::{Admission, Permit};
use super::*;
use crate::Engine;
use futures::channel::oneshot;
use futures::future::{Either, select};
use futures::task::AtomicWaker;
use std::collections::VecDeque;
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct Runtime {
    pub(super) port: Arc<Port>,
    _control: Arc<Control>,
}

struct Control(Arc<Port>);

impl Drop for Control {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl Runtime {
    pub fn id(&self) -> RuntimeId {
        self.port.id
    }

    /// Dropping this Future after registration releases the observation slot.
    /// The closing signal remains in effect.
    pub async fn shutdown(&self) -> Result<Arc<ShutdownReport>, ShutdownError> {
        self.port
            .check_access()
            .map_err(|_| ShutdownError::ReentrantHostAccess)?;
        let (sender, receiver) = oneshot::channel();
        let (first, slot) = {
            let mut transport = self.port.transport.lock().unwrap();
            let first = transport.request_close()?;
            let max = self.port.config.limits.admission.max_shutdown_observers;
            (first, transport.observe(sender, max))
        };
        let registration = slot.map(|slot| Registration {
            port: &self.port,
            slot,
        });
        if first {
            self.port.signal();
        }
        let _registration = registration?;
        self.port
            .observe(receiver)
            .await
            .map_err(|reason| match reason {
                AccessFailure::DriverGone => ShutdownError::DriverGone,
                reason => ShutdownError::OutcomeUnknown(reason),
            })
    }
}

type Observer = oneshot::Sender<Arc<ShutdownReport>>;

struct Registration<'a> {
    port: &'a Port,
    slot: usize,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        let removed = self
            .port
            .transport
            .lock()
            .unwrap()
            .observers
            .get_mut(self.slot)
            .and_then(Option::take);
        drop(removed);
    }
}

#[derive(Default)]
enum Phase {
    #[default]
    Open,
    Closing,
    Finished(ShutdownError),
}

#[derive(Default)]
struct Transport {
    failed_disposal: bool,
    phase: Phase,
    queue: VecDeque<Command>,
    observers: Vec<Option<Observer>>,
}

impl Transport {
    fn request_close(&mut self) -> Result<bool, ShutdownError> {
        match self.phase {
            Phase::Finished(reason) => Err(reason),
            Phase::Closing => Ok(false),
            Phase::Open => {
                self.phase = Phase::Closing;
                Ok(true)
            }
        }
    }

    fn observe(&mut self, sender: Observer, max: usize) -> Result<usize, ShutdownError> {
        if let Some(slot) = self.observers.iter().position(Option::is_none) {
            self.observers[slot] = Some(sender);
            return Ok(slot);
        }
        let slot = self.observers.len();
        if slot == max || self.observers.try_reserve(1).is_err() {
            return Err(ShutdownError::ObserverLimit);
        }
        self.observers.push(Some(sender));
        Ok(slot)
    }

    fn rejection(&self) -> Option<Rejection> {
        if self.failed_disposal {
            return Some(Rejection::DriverGone);
        }
        match self.phase {
            Phase::Open => None,
            Phase::Finished(ShutdownError::DriverGone) => Some(Rejection::DriverGone),
            _ => Some(Rejection::Closing),
        }
    }
}

pub(super) struct Port {
    pub(super) id: RuntimeId,
    pub(super) config: RuntimeConfig,
    pub(super) admission: Admission,
    transport: Mutex<Transport>,
    driver: AtomicWaker,
}

pub(super) enum Submission {
    Rejected(Rejection),
    Unknown(AccessFailure),
}

impl Port {
    pub(super) fn check_access(&self) -> Result<(), Rejection> {
        if native::reentrant(self.id) {
            Err(Rejection::ReentrantHostAccess)
        } else {
            Ok(())
        }
    }

    // A ready reply remains authoritative even when the waiter moves into a
    // callback. A pending reply would depend on this same Driver.
    async fn observe<T>(&self, mut receiver: oneshot::Receiver<T>) -> Result<T, AccessFailure> {
        poll_fn(|cx| match std::pin::Pin::new(&mut receiver).poll(cx) {
            Poll::Ready(result) => Poll::Ready(result.map_err(|_| AccessFailure::DriverGone)),
            Poll::Pending if native::reentrant(self.id) => {
                Poll::Ready(Err(AccessFailure::ReentrantHostAccess))
            }
            Poll::Pending => Poll::Pending,
        })
        .await
    }

    pub(super) fn register(&self, cx: &Context<'_>) {
        self.driver.register(cx.waker());
    }

    pub(super) fn closing(&self) -> bool {
        !matches!(self.transport.lock().unwrap().phase, Phase::Open)
    }

    fn close(&self) {
        let first = self.transport.lock().unwrap().request_close();
        if first == Ok(true) {
            self.signal();
        }
    }

    fn signal(&self) {
        self.admission.close();
        self.driver.wake();
    }

    pub(super) fn pop(&self) -> Option<Command> {
        self.transport.lock().unwrap().queue.pop_front()
    }

    pub(super) fn fail_disposal(&self) {
        let mut transport = self.transport.lock().unwrap();
        if matches!(transport.phase, Phase::Finished(_)) {
            return;
        }
        transport.failed_disposal = true;
        drop(transport);
        self.driver.wake();
    }

    pub(super) fn failed_disposal(&self) -> bool {
        self.transport.lock().unwrap().failed_disposal
    }

    pub(super) fn finish(&self, report: Option<&Arc<ShutdownReport>>) {
        let (queue, observers, report) = {
            let mut transport = self.transport.lock().unwrap();
            if matches!(transport.phase, Phase::Finished(_)) {
                return;
            }
            let report = report.filter(|_| !transport.failed_disposal);
            transport.phase = Phase::Finished(if report.is_some() {
                ShutdownError::AlreadyClosed
            } else {
                ShutdownError::DriverGone
            });
            (
                std::mem::take(&mut transport.queue),
                std::mem::take(&mut transport.observers),
                report,
            )
        };
        drop(self.driver.take());
        self.admission.close();
        drop(queue);
        if let Some(report) = report {
            for sender in observers.into_iter().flatten() {
                let _ = sender.send(Arc::clone(report));
            }
        }
    }

    async fn reserve(
        &self, bytes: usize, call: bool, deadline: Instant,
    ) -> Result<Permit, Rejection> {
        let clock = &self.config.clock;
        let mut acquire = pin!(self.admission.acquire(bytes, call));
        let mut timer = None;
        poll_fn(|cx| {
            self.check_access()?;
            if clock.now() >= deadline {
                return Poll::Ready(Err(Rejection::DeadlineExceeded));
            }
            match acquire.as_mut().poll(cx) {
                Poll::Ready(Err(Rejection::Closing)) => Poll::Ready(Err(self
                    .transport
                    .lock()
                    .unwrap()
                    .rejection()
                    .unwrap_or(Rejection::Closing))),
                Poll::Pending => timer
                    .get_or_insert_with(|| clock.sleep_until(deadline))
                    .as_mut()
                    .poll(cx)
                    .map(|()| Err(Rejection::DeadlineExceeded)),
                ready => ready,
            }
        })
        .await
    }

    pub(super) async fn request<T, E>(
        &self, bytes: usize, call: bool, timeout: Duration,
        make: impl FnOnce(Ticket<T, E>) -> Command,
    ) -> Result<T, E>
    where
        E: From<Rejection> + From<AccessFailure>,
    {
        match self.submit(bytes, call, timeout, make).await {
            Ok(reply) => reply,
            Err(Submission::Rejected(reason)) => Err(reason.into()),
            Err(Submission::Unknown(reason)) => Err(reason.into()),
        }
    }

    // Before envelope creation the caller retains its input. Afterwards
    // rejection travels with the envelope, returning the original provider.
    pub(super) async fn submit<T, E>(
        &self, bytes: usize, call: bool, timeout: Duration,
        make: impl FnOnce(Ticket<T, E>) -> Command,
    ) -> Result<Result<T, E>, Submission> {
        use Submission::Rejected;
        self.check_access().map_err(Rejected)?;
        let clock = &self.config.clock;
        let deadline = clock
            .now()
            .checked_add(timeout)
            .ok_or(Rejected(Rejection::InvalidTimeout))?;
        let permit = self
            .reserve(bytes, call, deadline)
            .await
            .map_err(Rejected)?;
        let (reply, receiver) = oneshot::channel();
        let command = make(Ticket {
            deadline,
            permit,
            reply,
        });
        // Keep compaction, host clocks, rejection, drops and wakes outside
        // the short transport lock.
        let expired = clock.now() >= deadline;
        {
            let mut transport = self.transport.lock().unwrap();
            let rejection = self
                .check_access()
                .err()
                .or_else(|| transport.rejection())
                .or_else(|| expired.then_some(Rejection::DeadlineExceeded));
            if let Some(reason) = rejection {
                drop(transport);
                command.reject(reason);
            } else {
                transport.queue.push_back(command);
                drop(transport);
                self.driver.wake();
            }
        }
        self.observe(receiver).await.map_err(Submission::Unknown)
    }
}

pub(super) struct Ticket<T, E> {
    pub(super) deadline: Instant,
    permit: Permit,
    reply: oneshot::Sender<Result<T, E>>,
}

impl<T, E> Ticket<T, E> {
    pub(super) fn cancelled(&mut self, cx: &mut Context<'_>) -> bool {
        self.reply.poll_canceled(cx).is_ready()
    }

    pub(super) fn send(self, result: Result<T, E>) {
        drop(self.permit);
        let _ = self.reply.send(result);
    }
}

impl Engine {
    pub fn runtime(
        &self, mut config: RuntimeConfig,
    ) -> Result<(Runtime, Driver), RuntimeCreateError> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        config.limits.validate()?;
        let id = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| RuntimeCreateError::IdExhausted)?;
        // Each queued command owns an admission permit. Reserve the exact
        // maximum before sharing the transport, avoiding allocation under lock.
        let mut transport = Transport::default();
        transport
            .queue
            .try_reserve_exact(config.limits.admission.max_external_requests)
            .map_err(|_| RuntimeCreateError::QueueCapacityUnavailable)?;
        let observation = config.observation.take();
        let port = Arc::new(Port {
            id: RuntimeId(id),
            admission: Admission::new(&config.limits.admission),
            config,
            transport: Mutex::new(transport),
            driver: AtomicWaker::new(),
        });
        let runtime = Runtime {
            _control: Arc::new(Control(Arc::clone(&port))),
            port: Arc::clone(&port),
        };
        Ok((runtime, Driver::new(self.clone(), port, observation)))
    }

    /// Drive one operation and its domain together. If the Driver finishes
    /// first, the operation gets exactly one final poll, including any side
    /// effects that poll may perform. Dropping run forces synchronous teardown.
    pub async fn run<F, Fut, T, E>(
        &self, config: RuntimeConfig, operation: F,
    ) -> Result<RunSuccess<T>, RunError<T, E>>
    where
        F: FnOnce(Runtime) -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let (runtime, driver) = self.runtime(config).map_err(RunError::Create)?;
        let business = Box::pin(operation(runtime.clone()));
        let driver = pin!(driver.run());
        let (result, cleanup) = match select(business, driver).await {
            Either::Left((result, driver)) => {
                runtime.port.close();
                (result, driver.await)
            }
            Either::Right((driver, mut business)) => {
                let last = poll_fn(|cx| Poll::Ready(business.as_mut().poll(cx))).await;
                drop(business);
                match last {
                    Poll::Ready(result) => (result, driver),
                    Poll::Pending => return Err(RunError::Interrupted { driver }),
                }
            }
        };
        match (result, cleanup) {
            (Err(error), cleanup) => Err(RunError::Business { error, cleanup }),
            (Ok(value), Ok(shutdown)) if shutdown.is_clean() => Ok(RunSuccess { value, shutdown }),
            (Ok(value), cleanup) => Err(RunError::Cleanup {
                value,
                cleanup: match cleanup {
                    Ok(report) => RunCleanupFailure::Report(report),
                    Err(error) => RunCleanupFailure::Driver(error),
                },
            }),
        }
    }
}
