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
        receiver.await.map_err(|_| ShutdownError::DriverGone)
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
    admission: Admission,
    transport: Mutex<Transport>,
    driver: AtomicWaker,
}

impl Port {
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

    pub(super) fn finish(&self, report: Option<&Arc<ShutdownReport>>) {
        let (queue, observers) = {
            let mut transport = self.transport.lock().unwrap();
            if matches!(transport.phase, Phase::Finished(_)) {
                return;
            }
            transport.phase = Phase::Finished(if report.is_some() {
                ShutdownError::AlreadyClosed
            } else {
                ShutdownError::DriverGone
            });
            (
                std::mem::take(&mut transport.queue),
                std::mem::take(&mut transport.observers),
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
        let clock = &self.config.clock;
        let deadline = clock
            .now()
            .checked_add(timeout)
            .ok_or(Rejection::InvalidTimeout)?;
        let permit = self.reserve(bytes, call, deadline).await?;
        let (reply, receiver) = oneshot::channel();
        let command = make(Ticket {
            deadline,
            permit,
            reply,
        });
        // Clock is host code. Never invoke it under the transport lock.
        if clock.now() >= deadline {
            return Err(Rejection::DeadlineExceeded.into());
        }
        {
            let mut transport = self.transport.lock().unwrap();
            if let Some(reason) = transport.rejection() {
                return Err(reason.into());
            }
            transport.queue.push_back(command);
        }
        self.driver.wake();
        // Only the Driver may decide expiration after handoff.
        receiver.await.map_err(|_| AccessFailure::DriverGone)?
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
    pub fn runtime(&self, config: RuntimeConfig) -> Result<(Runtime, Driver), RuntimeCreateError> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        config.limits.validate()?;
        let id = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .map_err(|_| RuntimeCreateError::IdExhausted)?;
        let port = Arc::new(Port {
            id: RuntimeId(id),
            admission: Admission::new(&config.limits.admission),
            config,
            transport: Mutex::default(),
            driver: AtomicWaker::new(),
        });
        let runtime = Runtime {
            _control: Arc::new(Control(Arc::clone(&port))),
            port: Arc::clone(&port),
        };
        Ok((runtime, Driver::new(self.clone(), port)))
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
