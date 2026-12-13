use super::*;
use crate::engine::backend::{Bridge, Reply};
use std::sync::atomic::{AtomicU8, Ordering};

type Wire<T> = Result<T, GuestError>;
// One private ticket follows a request through the mailbox, FIFO and child
// execution. Even a destroyed caller cannot free the slot while work remains.
const IDLE: u8 = 0;
const SENT: u8 = 1;
const ROUTED: u8 = 2;
struct TicketGuard(Arc<AtomicU8>);
impl Drop for TicketGuard {
    fn drop(&mut self) {
        self.0.store(IDLE, Ordering::Release);
    }
}
struct Sender<T>(oneshot::Sender<Wire<T>>, TicketGuard);
impl<T> Sender<T> {
    fn send(self, value: Wire<T>) -> Result<(), Wire<T>> {
        drop(self.1);
        self.0.send(value)
    }
}
type Actual = Result<(Option<Backend>, Wire<Vec<u8>>), Fault>;

pub(super) struct Internal {
    caller: InstanceId,
    serial: u64,
    request: Request,
    ticket: Arc<AtomicU8>,
}

enum Request {
    Bound(Box<str>, Sender<bool>),
    Call(Box<str>, Box<str>, Box<[u8]>, Sender<Vec<u8>>),
    Excess(Sender<()>),
}
impl Request {
    fn reject(self, why: GuestError) {
        match self {
            Self::Bound(_, tx) => {
                let _ = tx.send(Err(why));
            }
            Self::Call(_, _, _, tx) => {
                let _ = tx.send(Err(why));
            }
            Self::Excess(tx) => {
                let _ = tx.send(Err(why));
            }
        }
    }
}

struct Channel {
    caller: InstanceId,
    serial: u64,
    tx: mpsc::Sender<Internal>,
    ticket: Arc<AtomicU8>,
    identifier: usize,
    payload: usize,
}
impl Channel {
    fn send<T: Send + 'static>(&mut self, make: impl FnOnce(Sender<T>) -> Request) -> Reply<T> {
        if self
            .ticket
            .compare_exchange(IDLE, SENT, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Box::pin(async { Err(wasmtime::Error::msg("overlapping guest import")) });
        }
        let (tx, rx) = oneshot::channel();
        let sent = self
            .tx
            .try_send(Internal {
                caller: self.caller,
                serial: self.serial,
                ticket: self.ticket.clone(),
                request: make(Sender(tx, TicketGuard(self.ticket.clone()))),
            })
            .is_ok();
        Box::pin(async move {
            if !sent {
                return Err(wasmtime::Error::msg("internal channel unavailable"));
            }
            rx.await
                .map_err(|_| wasmtime::Error::msg("internal reply lost"))
        })
    }
    fn excess<T: Send + 'static>(&mut self) -> Reply<T> {
        let reply = self.send(Request::Excess);
        Box::pin(async move {
            match reply.await? {
                Err(error) => Ok(Err(error)),
                Ok(()) => Err(wasmtime::Error::msg("invalid rejection reply")),
            }
        })
    }
}
impl Bridge for Channel {
    fn is_bound(&mut self, alias: String) -> Reply<bool> {
        if alias.len() > self.identifier {
            return self.excess();
        }
        self.send(|tx| Request::Bound(alias.into_boxed_str(), tx))
    }
    fn call(&mut self, alias: String, method: String, payload: Vec<u8>) -> Reply<Vec<u8>> {
        if alias.len() > self.identifier
            || method.len() > self.identifier
            || payload.len() > self.payload
        {
            return self.excess();
        }
        self.send(|tx| {
            Request::Call(
                alias.into_boxed_str(),
                method.into_boxed_str(),
                payload.into_boxed_slice(),
                tx,
            )
        })
    }
}

// The Driver is the only writer. Descendants share the root budget and never
// extend its deadline. No per-wait edge graph is needed for the fixed DAG.
#[derive(Clone, Copy)]
pub(super) struct Scope {
    pub(super) deadline: Instant,
    root: Option<u64>,
    depth: usize,
    caller: Caller,
}
pub(super) struct Active {
    serial: u64,
    pub(super) scope: Scope,
    ticket: Arc<AtomicU8>,
    residual: Option<Box<Work>>,
}

impl Entry {
    // A residual retains capacity and its original scope only. It is no
    // longer a live consumer, provider or queryable instance.
    pub(super) fn residual(&self) -> bool {
        matches!(&self.slot, Slot::Active(active) if active.residual.is_some())
    }
}

enum Destination {
    Root(Root),
    Child(Sender<Vec<u8>>),
}
pub(super) struct Pending {
    pub(super) scope: Scope,
    call: Call,
    reply: Destination,
}

impl Pending {
    pub(super) fn invalid(
        &mut self, cx: &mut Context<'_>, now: Instant, closing: bool, phase: InstanceStatus,
    ) -> Option<Rejection> {
        if let Destination::Child(tx) = &self.reply
            && tx.0.is_canceled()
        {
            return Some(Rejection::Unavailable);
        }
        if let Destination::Root(ticket) = &mut self.reply {
            if closing {
                return Some(Rejection::Closing);
            }
            if phase != InstanceStatus::Running || ticket.cancelled(cx) {
                return Some(Rejection::NotRunning);
            }
        }
        (now >= self.scope.deadline).then_some(Rejection::DeadlineExceeded)
    }
    pub(super) fn reject(self, reason: Rejection) {
        drop(self.call);
        match self.reply {
            Destination::Root(t) => t.send(Err(reason.into())),
            Destination::Child(tx) => {
                let _ = tx.send(Err(if reason == Rejection::DeadlineExceeded {
                    GuestError::DeadlineExceeded
                } else {
                    GuestError::Unavailable
                }));
            }
        }
    }
}

enum Kind {
    Instantiate,
    Init,
    Call(Destination),
    Stop,
    Dispose,
}

pub(super) struct Work {
    id: InstanceId,
    serial: u64,
    kind: Kind,
    outcome: Actual,
    disposal_failure: Option<Fault>,
}

pub(super) enum Completed {
    Safe(Wire<Vec<u8>>),
    Failed(CompletionFailure),
    Fault(Fault),
}

impl Completed {
    fn reply(
        self, id: InstanceId, destination: Destination, native: bool,
        disposal_failure: Option<Fault>,
    ) {
        match destination {
            Destination::Root(t) => t.send(match self {
                Self::Safe(result) => result.map_err(|e| {
                    CallError::Returned(match e {
                        GuestError::Application(bytes) if native => {
                            ReturnedError::NativeApplication(bytes.into_boxed_slice())
                        }
                        other => ReturnedError::GuestReported(other),
                    })
                }),
                Self::Failed(f) => Err(CallError::AfterExecution(f)),
                Self::Fault(fault) => Err(CallError::ExecutionFault(FaultSummary {
                    id,
                    fault,
                    disposal_failure,
                })),
            }),
            Destination::Child(tx) => {
                let _ = tx.send(match self {
                    Self::Safe(result) => result,
                    Self::Failed(f) if f.deadline_exceeded => Err(GuestError::DeadlineExceeded),
                    Self::Failed(_) => Err(GuestError::PayloadTooLarge),
                    Self::Fault(_) => Err(GuestError::ProviderFault),
                });
            }
        }
    }
}

impl Core {
    fn scope(&self, deadline: Instant) -> Scope {
        Scope {
            deadline,
            root: None,
            depth: 0,
            caller: Caller::Host,
        }
    }
    pub(super) fn root(
        &mut self, id: InstanceId, call: Call, t: Root, cx: &mut Context<'_>,
    ) -> Result<(), DriverFailure> {
        let pending = Pending {
            scope: self.scope(t.deadline),
            call,
            reply: Destination::Root(t),
        };
        let entry = match self.entry(id) {
            Ok(e) => e,
            Err(e) => {
                pending.reject(e);
                return Ok(());
            }
        };
        if entry.phase != InstanceStatus::Running {
            pending.reject(Rejection::NotRunning);
            return Ok(());
        }
        if !entry
            .info
            .contract()
            .export(&pending.call.capability)
            .is_some_and(|s| s.contains(&pending.call.method))
        {
            pending.reject(Rejection::UnknownMethod);
            return Ok(());
        }
        self.enqueue(id, pending, cx)
    }
    fn enqueue(
        &mut self, id: InstanceId, pending: Pending, cx: &mut Context<'_>,
    ) -> Result<(), DriverFailure> {
        let now = self.now();
        let e = self
            .entries
            .get_mut(&id)
            .ok_or(DriverFailure("missing target"))?;
        // Count only live predecessors. Expiration and cancellation are
        // irreversible. Leave their replies to the bounded pruning pass.
        let mut earlier = false;
        let mut roots = 0;
        for prev in &mut e.queue {
            if prev.invalid(cx, now, self.closing, e.phase).is_none() {
                earlier = true;
                roots += usize::from(matches!(prev.reply, Destination::Root(_)));
            }
        }
        if matches!(e.slot, Slot::Idle(_)) && !earlier {
            return self.dispatch_one(id, pending, cx);
        }
        if matches!(pending.reply, Destination::Root(_))
            && roots >= self.port.config.limits.calls.max_pending_roots_per_instance
        {
            pending.reject(Rejection::QueueFull);
        } else {
            e.queue.push_back(pending);
        }
        Ok(())
    }

    pub(super) fn route(
        &mut self, msg: Internal, cx: &mut Context<'_>,
    ) -> Result<(), DriverFailure> {
        let caller = self
            .entries
            .get(&msg.caller)
            .ok_or(DriverFailure("missing caller"))?;
        let Slot::Active(active) = &caller.slot else {
            return Err(DriverFailure("inactive caller"));
        };
        if active.serial != msg.serial {
            return Err(DriverFailure("stale execution"));
        }
        if !Arc::ptr_eq(&active.ticket, &msg.ticket)
            || msg
                .ticket
                .compare_exchange(SENT, ROUTED, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return Err(DriverFailure("invalid or repeated guest request"));
        }
        let mut scope = active.scope;
        let root = scope
            .root
            .ok_or(DriverFailure("import outside invocation"))?;
        let remaining = self
            .budgets
            .get_mut(&root)
            .ok_or(DriverFailure("missing root scope"))?;
        if *remaining == 0 {
            msg.request.reject(GuestError::BudgetExhausted);
            return Ok(());
        }
        *remaining -= 1;
        if active.residual.is_some() {
            msg.request.reject(GuestError::Unavailable);
            return Ok(());
        }
        if self.now() >= scope.deadline {
            msg.request.reject(GuestError::DeadlineExceeded);
            return Ok(());
        }
        let alias = match &msg.request {
            Request::Excess(_) => {
                msg.request.reject(GuestError::PayloadTooLarge);
                return Ok(());
            }
            Request::Bound(a, _) | Request::Call(a, ..) => a,
        };
        if !ostler_contract::is_identifier(alias) {
            msg.request.reject(GuestError::UnknownImport);
            return Ok(());
        }
        if let Request::Call(_, method, ..) = &msg.request
            && !ostler_contract::is_identifier(method)
        {
            msg.request.reject(GuestError::MethodDenied);
            return Ok(());
        }
        let Some(import) = caller.info.contract().import(alias) else {
            msg.request.reject(GuestError::UnknownImport);
            return Ok(());
        };
        let target = caller.bindings.get(alias).copied();
        match msg.request {
            Request::Bound(_, tx) => {
                let _ = tx.send(Ok(target.is_some()));
            }
            Request::Call(_, method, payload, tx) => {
                let Some(id) = target else {
                    let _ = tx.send(Err(GuestError::NotBound));
                    return Ok(());
                };
                if !import.allows(&method) {
                    let _ = tx.send(Err(GuestError::MethodDenied));
                    return Ok(());
                }
                if scope.depth >= self.port.config.limits.calls.max_depth {
                    let _ = tx.send(Err(GuestError::BudgetExhausted));
                    return Ok(());
                }
                scope.depth += 1;
                scope.caller = Caller::Instance(msg.caller);
                // Consumer-closed drains and immutable edges ensure only
                // already admitted work or cleanup can reach a draining target.
                if !self.entry(id).is_ok_and(|e| {
                    e.initialized
                        && matches!(
                            e.phase,
                            InstanceStatus::Running
                                | InstanceStatus::Ready
                                | InstanceStatus::Draining
                        )
                }) {
                    let _ = tx.send(Err(GuestError::Unavailable));
                    return Ok(());
                }
                if !self.entries[&id]
                    .info
                    .contract()
                    .export(import.capability())
                    .is_some_and(|methods| methods.contains(&method))
                {
                    return Err(DriverFailure("binding no longer matches its provider"));
                }
                let call = Call {
                    capability: import.capability().clone(),
                    method,
                    payload,
                };
                self.enqueue(
                    id,
                    Pending {
                        scope,
                        call,
                        reply: Destination::Child(tx),
                    },
                    cx,
                )?;
            }
            Request::Excess(_) => unreachable!(),
        }
        Ok(())
    }

    pub(super) fn dispatch(&mut self, cx: &mut Context<'_>) -> Result<bool, DriverFailure> {
        use std::ops::Bound::{Excluded, Unbounded};
        let after = self.last_dispatch.map_or(Unbounded, Excluded);
        let ready = self
            .entries
            .range((after, Unbounded))
            .chain(self.entries.iter())
            .take(self.entries.len())
            .find(|(_, e)| matches!(e.slot, Slot::Idle(_)) && !e.queue.is_empty());
        if let Some((&id, _)) = ready {
            self.last_dispatch = Some(id);
            let pending = self
                .entries
                .get_mut(&id)
                .unwrap()
                .queue
                .pop_front()
                .unwrap();
            self.dispatch_one(id, pending, cx)?;
            return Ok(true);
        }
        Ok(false)
    }
    fn dispatch_one(
        &mut self, id: InstanceId, mut pending: Pending, cx: &mut Context<'_>,
    ) -> Result<(), DriverFailure> {
        let now = self.now();
        let entry = self.entries.get_mut(&id).unwrap();
        if let Some(r) = pending.invalid(cx, now, self.closing, entry.phase) {
            pending.reject(r);
            return Ok(());
        }
        let Call {
            capability,
            method,
            payload,
        } = pending.call;
        self.launch(
            id,
            pending.scope,
            Kind::Call(pending.reply),
            Some(Invocation::Call {
                capability,
                method,
                payload,
            }),
        )
    }
    pub(super) fn prepare(
        &mut self, id: InstanceId, deadline: Instant,
    ) -> Result<(), DriverFailure> {
        self.launch(id, self.scope(deadline), Kind::Instantiate, None)
    }
    pub(super) fn init(&mut self, id: InstanceId, deadline: Instant) -> Result<(), DriverFailure> {
        self.entries.get_mut(&id).unwrap().needs_stop = true;
        self.launch(id, self.scope(deadline), Kind::Init, Some(Invocation::Init))
    }
    pub(super) fn stop(&mut self, id: InstanceId, deadline: Instant) -> Result<(), DriverFailure> {
        self.launch(id, self.scope(deadline), Kind::Stop, Some(Invocation::Stop))
    }
    // Overflowing the cleanup deadline forbids starting Stop. Retain the
    // instance and run disposal in the same owned work set as normal cleanup.
    pub(super) fn dispose_without_stop(&mut self, id: InstanceId) -> Result<(), DriverFailure> {
        self.launch(id, self.scope(self.now()), Kind::Dispose, None)
    }
    fn launch(
        &mut self, id: InstanceId, scope: Scope, kind: Kind, op: Option<Invocation>,
    ) -> Result<(), DriverFailure> {
        self.execution = self
            .execution
            .checked_add(1)
            .ok_or(DriverFailure("execution IDs exhausted"))?;
        let serial = self.execution;
        let entry = self
            .entries
            .get_mut(&id)
            .ok_or(DriverFailure("missing instance"))?;
        let mut scope = scope;
        if op.is_some() && scope.root.is_none() {
            scope.root = Some(serial);
            self.budgets
                .insert(serial, self.port.config.limits.calls.max_host_requests);
        }
        let ticket = Arc::new(AtomicU8::new(IDLE));
        let old = std::mem::replace(
            &mut entry.slot,
            Slot::Active(Active {
                serial,
                scope,
                ticket: ticket.clone(),
                residual: None,
            }),
        );
        let bridge = matches!(&old, Slot::Idle(Backend::Wasm(_))).then(|| Channel {
            ticket,
            caller: id,
            serial,
            tx: self.bridge.clone(),
            identifier: self.engine.config().contract.max_identifier_bytes,
            payload: self.port.config.limits.calls.max_payload_bytes,
        });
        let limits = self.port.config.limits.clone();
        let work = async move {
            let mut disposal_failure = None;
            let outcome = match (old, op) {
                (Slot::Idle(backend), None) if matches!(kind, Kind::Dispose) => {
                    if let Backend::Native(provider) = backend {
                        disposal_failure = provider.dispose();
                    }
                    Ok((None, Ok(Vec::new())))
                }
                (Slot::Pending(c), None) => WasmBackend::instantiate(c, &limits)
                    .await
                    .map(|b| (Some(Backend::Wasm(Box::new(b))), Ok(Vec::new()))),
                (Slot::Idle(Backend::Wasm(b)), Some(op)) => b
                    .execute(op, Box::new(bridge.expect("Wasm invocation has a bridge")))
                    .await
                    .map(|(b, result)| (Some(Backend::Wasm(Box::new(b))), result)),
                (Slot::Idle(Backend::Native(mut provider)), Some(op)) => {
                    let result = provider.invoke(&op, scope.caller, scope.deadline).await;
                    // A Stop result and destruction failure are independent facts.
                    // Finish both before the Driver can release the instance slot.
                    let backend = if result.is_err() || matches!(op, Invocation::Stop) {
                        disposal_failure = provider.dispose();
                        None
                    } else {
                        Some(Backend::Native(provider))
                    };
                    result.map(|reply| (backend, reply.map_err(GuestError::Application)))
                }
                _ => unreachable!("driver dispatched non-exclusive backend"),
            };
            Work {
                id,
                serial,
                kind,
                disposal_failure,
                outcome,
            }
        };
        // FuturesUnordered may poll several pending works in one call. A
        // callback can drop an unread rejection and poison the domain midway.
        let port = self.port.clone();
        self.works.push(Box::pin(async move {
            let mut work = std::pin::pin!(work);
            poll_fn(|cx| {
                if port.failed_disposal() {
                    Poll::Pending // the enclosing turn exits with DriverFailure
                } else {
                    work.as_mut().poll(cx)
                }
            })
            .await
        }));
        Ok(())
    }

    // Settle at most one orphaned parent per turn, without recursive
    // completion along the dependency chain.
    pub(super) fn settle_residual(&mut self) -> Result<bool, DriverFailure> {
        let work = self.entries.values_mut().find_map(|entry| {
            let Slot::Active(active) = &mut entry.slot else {
                return None;
            };
            if active.ticket.load(Ordering::Acquire) != IDLE {
                return None;
            }
            active.residual.take()
        });
        if let Some(work) = work {
            self.complete(*work)?;
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn complete(&mut self, work: Work) -> Result<(), DriverFailure> {
        let Work {
            id,
            serial,
            kind,
            disposal_failure,
            outcome,
        } = work;
        let now = self.now();
        let entry = self
            .entries
            .get_mut(&id)
            .ok_or(DriverFailure("completion without instance"))?;
        let Slot::Active(active) = std::mem::replace(&mut entry.slot, Slot::Absent) else {
            return Err(DriverFailure("inactive completion"));
        };
        if active.serial != serial {
            return Err(DriverFailure("wrong execution"));
        }
        if active.residual.is_some() {
            return Err(DriverFailure("duplicate completion"));
        }
        if active.ticket.load(Ordering::Acquire) != IDLE {
            if outcome.is_ok() || matches!(&outcome, Err(f) if f.kind == FaultKind::InternalFailure)
            {
                return Err(DriverFailure("invalid completion with outstanding import"));
            }
            for pending in entry.queue.drain(..) {
                pending.reject(Rejection::Unavailable);
            }
            entry.slot = Slot::Active(Active {
                residual: Some(Box::new(Work {
                    id,
                    serial,
                    kind,
                    disposal_failure,
                    outcome,
                })),
                ..active
            });
            self.record_activation_fault(id);
            return Ok(());
        }
        if active.scope.root == Some(serial) {
            self.budgets.remove(&serial);
        }
        if disposal_failure
            .as_ref()
            .is_some_and(|f| f.kind == FaultKind::InternalFailure)
        {
            return Err(DriverFailure("native disposal failed"));
        }
        if matches!(kind, Kind::Dispose) {
            return self.terminate(
                id,
                CleanupOutcome::Failed(CleanupFailure::InvalidDeadline),
                disposal_failure,
            );
        }
        let native = matches!(entry.info.source, InstanceSource::Native(_));
        let expired = now >= active.scope.deadline;
        let result = match outcome {
            Err(fault) if fault.kind == FaultKind::InternalFailure => {
                return Err(DriverFailure("backend invariant failed"));
            }
            Err(fault) => Completed::Fault(fault),
            Ok((backend, result)) => {
                if matches!(kind, Kind::Init) && result.is_ok() {
                    // A late Init still established real state for rollback.
                    entry.initialized = true;
                }
                if let Some(backend) = backend {
                    entry.slot = Slot::Idle(backend);
                } else if !native || !matches!(kind, Kind::Stop) {
                    return Err(DriverFailure("missing safe backend"));
                }
                let limit = self.port.config.limits.calls.max_payload_bytes;
                let observed = match &result {
                    Ok(v) | Err(GuestError::Application(v)) => v.len(),
                    _ => 0,
                };
                let output_limit = (observed > limit).then_some(OutputLimit { limit, observed });
                if expired || output_limit.is_some() {
                    Completed::Failed(CompletionFailure {
                        deadline_exceeded: expired,
                        output_limit,
                    })
                } else {
                    Completed::Safe(match result {
                        Ok(v) => Ok(v.into_boxed_slice().into_vec()),
                        Err(GuestError::Application(v)) => {
                            Err(GuestError::Application(v.into_boxed_slice().into_vec()))
                        }
                        Err(e) => Err(e),
                    })
                }
            }
        };
        match kind {
            Kind::Call(dest) => {
                if let Completed::Fault(f) = &result {
                    self.fault(id, f.clone(), disposal_failure.clone())
                }
                result.reply(id, dest, native, disposal_failure)
            }
            Kind::Instantiate => self.started(id, false, result)?,
            Kind::Init => self.started(id, true, result)?,
            Kind::Dispose => unreachable!("disposal has no invocation result"),
            Kind::Stop => self.stopped(id, result, native, disposal_failure)?,
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
