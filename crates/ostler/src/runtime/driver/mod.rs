//! The sole owner of instance state, lifecycle transitions and execution.
mod execution;
mod lifecycle;
mod observe;
mod plan;
use super::*;
use crate::engine::backend::{Backend as WasmBackend, Invocation};
use execution::{Active, Internal, Pending, Work};
use futures::{
    channel::{mpsc, oneshot},
    future::BoxFuture,
    stream::{FuturesUnordered, Stream},
};
use lifecycle::{Activation, Drain};
use native::Native;
use provide::{Offering, Provide};
use std::{
    collections::{BTreeMap, VecDeque},
    future::poll_fn,
    pin::Pin,
    task::{Context, Poll},
    time::Instant,
};

type Published = Vec<(BatchKey, Arc<InstanceInfo>)>;
type Start = Ticket<Published, StartError>;
type Stop = Ticket<StopReport, StopError>;
type Root = Ticket<Vec<u8>, CallError>;

pub(super) enum Command {
    Provide(Offering, Provide),
    Start(ActivationBatch, Start),
    Stop(Box<[InstanceId]>, Stop),
    Call(InstanceId, Call, Root),
    Lookup(InstanceId, Ticket<Arc<InstanceInfo>, QueryError>),
    Status(InstanceId, Ticket<InstanceStatus, QueryError>),
    Snapshot(Ticket<RuntimeSnapshot, QueryError>),
}

impl Command {
    fn expired(&mut self, cx: &mut Context<'_>, now: Instant, closing: bool) -> Option<Rejection> {
        macro_rules! check {
            ($ticket:expr) => {
                if closing {
                    Some(Rejection::Closing)
                } else if $ticket.cancelled(cx) {
                    Some(Rejection::Unavailable)
                } else if now >= $ticket.deadline {
                    Some(Rejection::DeadlineExceeded)
                } else {
                    None
                }
            };
        }
        match self {
            Self::Provide(_, t) => check!(t),
            Self::Start(_, t) => check!(t),
            Self::Stop(_, t) => check!(t),
            Self::Call(_, _, t) => check!(t),
            Self::Lookup(_, t) => check!(t),
            Self::Status(_, t) => check!(t),
            Self::Snapshot(t) => check!(t),
        }
    }
    pub(super) fn reject(self, reason: Rejection) {
        match self {
            Self::Provide(spec, t) => t.send(Err((reason, spec))),
            Self::Start(batch, t) => {
                drop(batch);
                t.send(Err(reason.into()))
            }
            Self::Stop(ids, t) => {
                drop(ids);
                t.send(Err(reason.into()))
            }
            Self::Call(_, call, t) => {
                drop(call);
                t.send(Err(reason.into()))
            }
            Self::Lookup(_, t) => t.send(Err(reason.into())),
            Self::Status(_, t) => t.send(Err(reason.into())),
            Self::Snapshot(t) => t.send(Err(reason.into())),
        }
    }
}

struct Entry {
    info: Arc<InstanceInfo>,
    bindings: BTreeMap<Box<str>, InstanceId>,
    phase: InstanceStatus,
    slot: Slot,
    queue: VecDeque<Pending>,
    initialized: bool,
    needs_stop: bool,
}
enum Backend {
    Wasm(Box<WasmBackend>),
    Native(Native),
}
enum Slot {
    Pending(Component),
    Idle(Backend),
    Active(Active),
    Absent,
}

impl Entry {
    fn pending(
        info: Arc<InstanceInfo>, component: Component, bindings: BTreeMap<Box<str>, InstanceId>,
    ) -> Self {
        Self {
            info,
            bindings,
            phase: InstanceStatus::Starting,
            slot: Slot::Pending(component),
            queue: VecDeque::new(),
            initialized: false,
            needs_stop: false,
        }
    }
}

pub struct Driver {
    port: Arc<Port>,
    core: Option<Core>,
}
struct Core {
    observation: Option<ObservationProducer>,
    engine: Engine,
    port: Arc<Port>,
    last_id: u64,
    execution: u64,
    last_dispatch: Option<InstanceId>,
    budgets: BTreeMap<u64, usize>,
    entries: BTreeMap<InstanceId, Entry>,
    works: FuturesUnordered<BoxFuture<'static, Work>>,
    internal: mpsc::Receiver<Internal>,
    bridge: mpsc::Sender<Internal>,
    management: VecDeque<Command>,
    activation: Option<Activation>,
    drain: Option<Drain>,
    closing: bool,
    report: ShutdownReport,
    timer: Option<(Instant, BoxFuture<'static, ()>)>,
}

impl Driver {
    pub(super) fn new(
        engine: Engine, port: Arc<Port>, observation: Option<ObservationProducer>,
    ) -> Self {
        // One reserved sender slot per active synchronous Guest. An import
        // cannot issue another request until this one's reply has arrived.
        let (bridge, internal) = mpsc::channel(0);
        Self {
            port: port.clone(),
            core: Some(Core {
                observation,
                engine,
                port,
                last_id: 0,
                execution: 0,
                last_dispatch: None,
                budgets: BTreeMap::new(),
                entries: BTreeMap::new(),
                works: FuturesUnordered::new(),
                internal,
                bridge,
                management: VecDeque::new(),
                activation: None,
                drain: None,
                closing: false,
                report: ShutdownReport {
                    terminated: Box::new([]),
                    interrupted_activation: None,
                    fault_during_shutdown: false,
                },
                timer: None,
            }),
        }
    }

    pub async fn run(mut self) -> DriverOutcome {
        let result = poll_fn(|cx| self.core.as_mut().unwrap().turn(cx)).await;
        let events = self.core.as_mut().unwrap().observation.take();
        drop(self.core.take());
        self.port.finish(result.as_ref().ok());
        let result = if self.port.failed_disposal() {
            Err(DriverFailure("native disposal failed"))
        } else {
            result
        };
        if let Some(mut events) = events {
            let (kind, end, text) = match &result {
                Ok(_) => (EventKind::RuntimeClosed, ObservationEnd::Normal, None),
                Err(error) => (
                    EventKind::RuntimeFatal,
                    ObservationEnd::FatalKnown,
                    Some(error.0),
                ),
            };
            events.emit(self.port.id, self.port.config.clock.now(), kind, text);
            events.finish(end);
        }
        result
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        if let Some(mut core) = self.core.take() {
            let events = core.observation.take();
            drop(core);
            self.port.finish(None);
            drop(events);
        }
    }
}

impl Core {
    fn now(&self) -> Instant {
        self.port.config.clock.now()
    }
    fn entry(&self, id: InstanceId) -> Result<&Entry, Rejection> {
        if id.0 != self.port.id {
            return Err(Rejection::WrongRuntime);
        }
        self.entries
            .get(&id)
            .filter(|entry| !entry.residual())
            .ok_or(Rejection::Unavailable)
    }
    fn accept(&mut self, mut cmd: Command, cx: &mut Context<'_>) -> Result<(), DriverFailure> {
        let (operation, target) = cmd.operation();
        if let Some(reason) = cmd.expired(cx, self.now(), self.closing) {
            self.request_event(operation, target, false);
            cmd.reject(reason);
            return Ok(());
        }
        match cmd {
            Command::Provide(..) | Command::Start(..) | Command::Stop(..) => {
                self.management.push_back(cmd)
            }
            Command::Call(id, call, t) => self.root(id, call, t, cx)?,
            Command::Lookup(id, t) => {
                let result = self.entry(id).and_then(|e| {
                    if e.phase == InstanceStatus::Running {
                        Ok(e.info.clone())
                    } else {
                        Err(Rejection::NotRunning)
                    }
                });
                self.request_event(operation, target, result.is_ok());
                t.send(result.map_err(Into::into));
            }
            Command::Status(id, t) => {
                let result = self.entry(id).map(|e| e.phase);
                self.request_event(operation, target, result.is_ok());
                t.send(result.map_err(Into::into));
            }
            Command::Snapshot(t) => {
                self.request_event(operation, target, true);
                t.send(Ok(self.snapshot()));
            }
        }
        Ok(())
    }

    fn check_disposal(&self) -> Result<(), DriverFailure> {
        if self.port.failed_disposal() {
            return Err(DriverFailure("abandoned native disposal failed"));
        }
        Ok(())
    }

    fn turn(&mut self, cx: &mut Context<'_>) -> Poll<DriverOutcome> {
        self.port.register(cx);
        let limit = self.port.config.limits.driver_turn_events;
        for _ in 0..limit {
            self.check_disposal()?;
            let mut progress = false;
            if !self.closing && self.port.closing() {
                self.closing = true;
                self.emit(EventKind::RuntimeClosing);
                if let Some(a) = &mut self.activation {
                    a.close();
                }
                progress = true;
            }
            if let Some(cmd) = self.port.pop() {
                self.accept(cmd, cx)?;
                self.check_disposal()?;
                progress = true;
            }
            if let Poll::Ready(Some(req)) = Pin::new(&mut self.internal).poll_next(cx) {
                self.route(req, cx)?;
                progress = true;
            }
            let work = Pin::new(&mut self.works).poll_next(cx);
            self.check_disposal()?;
            if let Poll::Ready(Some(work)) = work {
                self.complete(work)?;
                progress = true;
            }
            let mut nearest = None;
            progress |= self.prune(cx, &mut nearest);
            self.check_disposal()?;
            if self.settle_residual()? {
                progress = true;
            }
            if self.lifecycle(cx)? {
                progress = true;
            }
            self.check_disposal()?;
            if self.dispatch(cx)? {
                progress = true;
            }
            if !progress {
                if self.closing
                    && self.entries.is_empty()
                    && self.drain.is_none()
                    && self.activation.is_none()
                    && self.works.is_empty()
                    && self.management.is_empty()
                {
                    let report = std::mem::replace(
                        &mut self.report,
                        ShutdownReport {
                            terminated: Box::new([]),
                            interrupted_activation: None,
                            fault_during_shutdown: false,
                        },
                    );
                    return Poll::Ready(Ok(Arc::new(report)));
                }
                self.arm(cx, nearest);
                return Poll::Pending;
            }
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    }

    fn arm(&mut self, cx: &mut Context<'_>, deadline: Option<Instant>) {
        if self.timer.as_ref().map(|t| t.0) != deadline {
            self.timer = deadline.map(|t| (t, self.port.config.clock.sleep_until(t)));
        }
        if let Some((_, timer)) = &mut self.timer
            && timer.as_mut().poll(cx).is_ready()
        {
            self.timer = None;
            cx.waker().wake_by_ref();
        }
    }
    // Inspect bounded queues for cancellation and the next wakeup, committing
    // at most one removal per category. Never reorder surviving FIFO entries.
    fn prune(&mut self, cx: &mut Context<'_>, nearest: &mut Option<Instant>) -> bool {
        let now = self.now();
        let mut track = |at: Instant| {
            *nearest = Some(nearest.map_or(at, |old| at.min(old)));
        };
        if let Some(deadline) = self.activation.as_ref().and_then(Activation::deadline)
            && deadline > now
        {
            track(deadline);
        }
        let mut removed = false;
        for (index, cmd) in self.management.iter_mut().enumerate() {
            if let Some(reason) = cmd.expired(cx, now, self.closing) {
                let (op, target) = cmd.operation();
                self.management.remove(index).unwrap().reject(reason);
                self.request_event(op, target, false);
                removed = true;
                break;
            }
            track(match cmd {
                Command::Provide(_, t) => t.deadline,
                Command::Start(_, t) => t.deadline,
                Command::Stop(_, t) => t.deadline,
                _ => unreachable!(),
            });
        }
        for entry in self.entries.values_mut() {
            if let Slot::Active(active) = &entry.slot
                && active.scope.deadline > now
            {
                track(active.scope.deadline);
            }
            for (index, item) in entry.queue.iter_mut().enumerate() {
                if let Some(reason) = item.invalid(cx, now, self.closing, entry.phase) {
                    let id = entry.info.id();
                    let op = item.operation();
                    entry.queue.remove(index).unwrap().reject(reason);
                    self.request_event(op, Some(id), false);
                    return true;
                }
                track(item.scope.deadline);
            }
        }
        removed
    }
}
