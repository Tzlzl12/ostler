use super::*;
use execution::Completed;

pub(super) struct Activation {
    members: Vec<(BatchKey, InstanceId)>,
    ticket: Start,
    failed: Option<StartCause>,
    faults: Vec<MemberTermination>,
}

impl Activation {
    pub(super) fn close(&mut self) {
        self.failed.get_or_insert(StartCause::Closing);
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.failed.is_none().then_some(self.ticket.deadline)
    }
}

enum Purpose {
    Stop(Stop),
    Rollback(Start, StartCause),
    Shutdown,
}
pub(super) struct Drain {
    purpose: Purpose,
    order: Vec<InstanceId>,
    keys: BTreeMap<InstanceId, BatchKey>,
    terminated: Vec<MemberTermination>,
}

impl Core {
    pub(super) fn lifecycle(&mut self, cx: &mut Context<'_>) -> Result<bool, DriverFailure> {
        if self.drain.is_some() {
            return self.clean();
        }
        if self.activation.is_some() {
            return self.activate();
        }
        if self.closing {
            if self.entries.is_empty() {
                return Ok(false);
            }
            let order = self.entries.keys().copied().collect();
            self.begin_drain(Purpose::Shutdown, order, BTreeMap::new(), Vec::new());
            return Ok(true);
        }
        if let Some(cmd) = self.management.pop_front() {
            match cmd {
                Command::Provide(spec, ticket) => self.provide(spec, ticket, cx),
                Command::Start(batch, mut ticket) => {
                    let plan = match self.plan(batch) {
                        Ok(p) => p,
                        Err(e) => {
                            self.request_event(Operation::Start, None, false);
                            ticket.send(Err(e.into()));
                            return Ok(true);
                        }
                    };
                    if let Some(reason) = self.before_commit(&mut ticket, cx) {
                        self.request_event(Operation::Start, None, false);
                        drop(plan);
                        ticket.send(Err(reason.into()));
                        return Ok(true);
                    }
                    self.entries.extend(plan.entries);
                    self.request_event(Operation::Start, None, true);
                    for &(_, id) in &plan.members {
                        self.emit(EventKind::PhaseChanged {
                            id,
                            phase: InstanceStatus::Starting,
                        });
                    }
                    self.activation = Some(Activation {
                        members: plan.members,
                        ticket,
                        failed: None,
                        faults: vec![],
                    });
                }
                Command::Stop(ids, mut ticket) => match self.stop_order(&ids) {
                    Err(e) => {
                        self.request_event(Operation::Stop, None, false);
                        ticket.send(Err(e.into()))
                    }
                    Ok(order) => {
                        if let Some(reason) = self.before_commit(&mut ticket, cx) {
                            self.request_event(Operation::Stop, None, false);
                            ticket.send(Err(reason.into()))
                        } else {
                            self.request_event(Operation::Stop, None, true);
                            self.begin_drain(
                                Purpose::Stop(ticket),
                                order,
                                BTreeMap::new(),
                                Vec::new(),
                            );
                        }
                    }
                },
                _ => return Err(DriverFailure("non-management request in lifecycle")),
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn provide(&mut self, spec: Offering, mut ticket: Provide, cx: &mut Context<'_>) {
        let limits = &self.port.config.limits.instances;
        let serial = self.last_id.checked_add(1);
        let rejection = if spec.descriptor.contract().imports().next().is_some()
            || spec
                .descriptor
                .validate(&self.engine.config().contract)
                .is_err()
        {
            Some(Rejection::InvalidDescriptor)
        } else if self.entries.len() >= limits.max_instances {
            Some(Rejection::InstanceLimit(
                LimitResource::Instances.violation(limits.max_instances, self.entries.len() + 1),
            ))
        } else if serial.is_none() {
            Some(Rejection::IdExhausted)
        } else {
            self.before_commit(&mut ticket, cx)
        };
        if let Some(reason) = rejection {
            self.request_event(Operation::Provide, None, false);
            ticket.send(Err((reason, spec)));
            return;
        }
        self.last_id = serial.unwrap();
        let id = InstanceId(self.port.id, self.last_id);
        let info = Arc::new(InstanceInfo {
            id,
            label: spec.label,
            source: InstanceSource::Native(*spec.descriptor),
        });
        self.entries.insert(
            id,
            Entry {
                info: info.clone(),
                bindings: BTreeMap::new(),
                phase: InstanceStatus::Running,
                slot: Slot::Idle(Backend::Native(spec.provider)),
                queue: VecDeque::new(),
                initialized: true,
                needs_stop: true,
            },
        );
        self.request_event(Operation::Provide, Some(id), true);
        self.emit(EventKind::InstancePublished { id });
        ticket.send(Ok(info));
    }

    fn before_commit<T, E>(
        &self, ticket: &mut Ticket<T, E>, cx: &mut Context<'_>,
    ) -> Option<Rejection> {
        if self.port.closing() {
            Some(Rejection::Closing)
        } else if self.now() >= ticket.deadline {
            Some(Rejection::DeadlineExceeded)
        } else if ticket.cancelled(cx) {
            Some(Rejection::Unavailable)
        } else {
            None
        }
    }

    fn activate(&mut self) -> Result<bool, DriverFailure> {
        let now = self.now();
        let a = self.activation.as_mut().unwrap();
        let deadline = a.ticket.deadline;
        if self.closing || self.port.closing() {
            a.failed.get_or_insert(StartCause::Closing);
        }
        if now >= deadline {
            a.failed.get_or_insert(StartCause::DeadlineExceeded);
        }
        let mut next = None;
        for (_, id) in &a.members {
            let Some(e) = self.entries.get(id) else {
                continue;
            };
            if matches!(e.slot, Slot::Active(_)) {
                return Ok(false);
            }
            if let Some(&provider) = e
                .bindings
                .values()
                .find(|&k| self.entries.get(k).is_none_or(Entry::residual))
            {
                a.failed.get_or_insert(StartCause::ProviderUnavailable {
                    member: *id,
                    provider,
                });
            }
            if e.phase == InstanceStatus::Starting && next.is_none_or(|(prev, _)| *id < prev) {
                next = Some((*id, matches!(e.slot, Slot::Pending(_))));
            }
        }
        if self.port.config.clock.now() >= deadline {
            a.failed.get_or_insert(StartCause::DeadlineExceeded);
        }
        if self.port.closing() {
            a.failed.get_or_insert(StartCause::Closing);
        }
        if let Some(cause) = a.failed.take() {
            let a = self.activation.take().unwrap();
            let keys: BTreeMap<_, _> = a.members.into_iter().map(|(key, id)| (id, key)).collect();
            let order = keys.keys().copied().collect();
            self.begin_drain(Purpose::Rollback(a.ticket, cause), order, keys, a.faults);
        } else if let Some((id, pending)) = next {
            if pending {
                self.prepare(id, deadline)?
            } else {
                self.init(id, deadline)?
            }
        } else {
            let a = self.activation.take().unwrap();
            let mut published = Vec::with_capacity(a.members.len());
            for (key, id) in a.members {
                let e = self
                    .entries
                    .get_mut(&id)
                    .ok_or(DriverFailure("missing ready member"))?;
                if !e.initialized || !matches!(e.slot, Slot::Idle(_)) {
                    return Err(DriverFailure("member not ready"));
                }
                e.phase = InstanceStatus::Running;
                published.push((key, e.info.clone()));
            }
            // All batch members are Running before the first publication.
            for (_, info) in &published {
                self.emit(EventKind::InstancePublished { id: info.id() });
            }
            a.ticket.send(Ok(published));
        }
        Ok(true)
    }

    pub(super) fn started(
        &mut self, id: InstanceId, init: bool, result: Completed,
    ) -> Result<(), DriverFailure> {
        let a = self
            .activation
            .as_mut()
            .ok_or(DriverFailure("no active batch"))?;
        match result {
            Completed::Safe(Ok(_)) => {
                if init {
                    self.phase(id, InstanceStatus::Ready);
                }
            }
            Completed::Safe(Err(err)) => {
                a.failed.get_or_insert(StartCause::Init(id, err));
            }
            Completed::Failed(f) => {
                // Enrich a deadline already recorded while this work was active.
                // A different first cause (such as Closing) keeps precedence.
                if matches!(a.failed, None | Some(StartCause::DeadlineExceeded)) {
                    let kind = if init {
                        ExecutionKind::Init
                    } else {
                        ExecutionKind::Instantiate
                    };
                    a.failed = Some(StartCause::AfterExecution(id, kind, f));
                }
            }
            Completed::Fault(f) => {
                if !init {
                    a.failed
                        .get_or_insert(StartCause::Instantiate(Box::new(f.clone())));
                }
                self.fault(f);
            }
        }
        Ok(())
    }

    pub(super) fn record_activation_fault(&mut self, id: InstanceId) {
        if let Some(a) = &mut self.activation
            && a.members.iter().any(|(_, member)| *member == id)
        {
            a.failed.get_or_insert(StartCause::ExecutionFault(id));
            return;
        }
        if let Some(a) = &mut self.activation
            && let Some(&(_, member)) = a.members.iter().find(|(_, member)| {
                self.entries
                    .get(member)
                    .is_some_and(|e| e.bindings.values().any(|p| *p == id))
            })
        {
            a.failed.get_or_insert(StartCause::ProviderUnavailable {
                member,
                provider: id,
            });
        }
    }

    pub(super) fn fault(&mut self, fault: FaultSummary) {
        let id = fault.id;
        let disposal_failure = fault.disposal_failure.clone();
        self.record_activation_fault(id);
        let mut entry = self.entries.remove(&id).unwrap();
        for p in entry.queue.drain(..) {
            self.request_event(p.operation(), Some(id), false);
            p.reject(Rejection::Unavailable)
        }
        self.emit(EventKind::InstanceTerminated { id });
        let mut member = MemberTermination {
            id,
            batch_key: None,
            reason: TerminationReason::ExecutionFault(fault),
            disposal_failure,
            cleanup: if entry.needs_stop {
                CleanupOutcome::UnsafeToInvoke
            } else {
                CleanupOutcome::NotRequired
            },
        };
        if let Some(a) = &mut self.activation
            && let Some((key, _)) = a.members.iter().find(|(_, i)| *i == id)
        {
            member.batch_key = Some(key.clone());
            a.faults.push(member);
            return;
        }
        if let Some(d) = &mut self.drain
            && d.order.contains(&id)
        {
            member.batch_key = d.keys.remove(&id);
            d.terminated.push(member);
        } else if self.closing {
            self.append_shutdown([member])
        }
    }

    fn begin_drain(
        &mut self, purpose: Purpose, order: Vec<InstanceId>, keys: BTreeMap<InstanceId, BatchKey>,
        terminated: Vec<MemberTermination>,
    ) {
        for id in &order {
            if let Some(e) = self.entries.get_mut(id)
                && !e.residual()
            {
                self.phase(*id, InstanceStatus::Draining);
            }
        }
        self.drain = Some(Drain {
            purpose,
            order,
            keys,
            terminated,
        });
    }

    fn clean(&mut self) -> Result<bool, DriverFailure> {
        let d = self.drain.as_ref().unwrap();
        // An active parent keeps its backend until every synchronous import
        // returns. No later root may enter this consumer-closed set.
        if d.order
            .iter()
            .filter_map(|id| self.entries.get(id))
            .any(|e| matches!(e.slot, Slot::Active(_)) || !e.queue.is_empty())
        {
            return Ok(false);
        }
        if let Some(&id) = d.order.last() {
            if let Some(e) = self.entries.get_mut(&id) {
                if e.needs_stop {
                    self.phase(id, InstanceStatus::Stopping);
                    if let Some(at) = self
                        .now()
                        .checked_add(self.port.config.limits.lifecycle.stop_timeout)
                    {
                        self.stop(id, at)?;
                    } else {
                        self.dispose_without_stop(id)?;
                    }
                } else {
                    self.terminate(id, CleanupOutcome::NotRequired, None)?;
                }
            } else {
                self.drain.as_mut().unwrap().order.pop();
            }
            return Ok(true);
        }
        let d = self.drain.take().unwrap();
        if self.closing || matches!(d.purpose, Purpose::Shutdown) {
            self.append_shutdown(d.terminated.iter().cloned());
        }
        let terminated = d.terminated.into_boxed_slice();
        match d.purpose {
            Purpose::Shutdown => {}
            Purpose::Stop(t) => t.send(Ok(StopReport { terminated })),
            Purpose::Rollback(t, cause) => {
                if self.closing {
                    self.report.interrupted_activation = Some(cause.clone())
                }
                t.send(Err(StartError::RolledBack {
                    cause,
                    members: terminated,
                }))
            }
        }
        Ok(true)
    }

    fn append_shutdown(&mut self, members: impl IntoIterator<Item = MemberTermination>) {
        let mut all = std::mem::take(&mut self.report.terminated).into_vec();
        all.extend(members);
        self.report.terminated = all.into_boxed_slice();
    }
    pub(super) fn stopped(
        &mut self, id: InstanceId, result: Completed, native: bool, disposal_failure: Option<Fault>,
    ) -> Result<(), DriverFailure> {
        let cleanup = match result {
            Completed::Safe(Ok(_)) => CleanupOutcome::Completed,
            Completed::Safe(Err(GuestError::Application(bytes))) if native => {
                CleanupOutcome::Failed(CleanupFailure::NativeApplication(bytes.into_boxed_slice()))
            }
            Completed::Safe(Err(error)) => CleanupOutcome::Failed(CleanupFailure::Returned(error)),
            Completed::Failed(f) => CleanupOutcome::Failed(CleanupFailure::AfterExecution(f)),
            Completed::Fault(f) => CleanupOutcome::Failed(CleanupFailure::Fault(f)),
        };
        self.terminate(id, cleanup, disposal_failure)
    }
    pub(super) fn terminate(
        &mut self, id: InstanceId, cleanup: CleanupOutcome, disposal_failure: Option<Fault>,
    ) -> Result<(), DriverFailure> {
        let d = self
            .drain
            .as_mut()
            .ok_or(DriverFailure("missing teardown"))?;
        if d.order.pop() != Some(id) {
            return Err(DriverFailure("teardown order"));
        }
        drop(self.entries.remove(&id));
        let reason = match d.purpose {
            Purpose::Stop(_) => TerminationReason::Requested,
            Purpose::Rollback(..) => TerminationReason::ActivationRollback,
            Purpose::Shutdown => TerminationReason::Shutdown,
        };
        d.terminated.push(MemberTermination {
            id,
            batch_key: d.keys.remove(&id),
            reason,
            disposal_failure,
            cleanup,
        });
        self.emit(EventKind::InstanceTerminated { id });
        Ok(())
    }
}
