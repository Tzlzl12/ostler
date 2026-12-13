//! Observation reads only committed Driver state. The producer is moved out
//! before teardown so resource destruction precedes the final delivery status.
use super::*;

impl Command {
    pub(super) fn operation(&self) -> (Operation, Option<InstanceId>) {
        match self {
            Self::Provide(..) => (Operation::Provide, None),
            Self::Start(..) => (Operation::Start, None),
            Self::Stop(..) => (Operation::Stop, None),
            Self::Call(id, ..) => (Operation::Call, Some(*id)),
            Self::Lookup(id, _) => (Operation::Lookup, Some(*id)),
            Self::Status(id, _) => (Operation::Status, Some(*id)),
            Self::Snapshot(_) => (Operation::Snapshot, None),
        }
    }
}

impl Core {
    pub(super) fn detailed(&self) -> bool {
        self.observation
            .as_ref()
            .is_some_and(ObservationProducer::detailed)
    }

    pub(super) fn emit(&mut self, kind: EventKind) {
        if self.observation.is_some() && (!kind.detailed() || self.detailed()) {
            self.emit_at(self.now(), kind);
        }
    }

    pub(super) fn emit_at(&mut self, at: Instant, kind: EventKind) {
        if let Some(events) = &mut self.observation {
            let text = match kind {
                EventKind::InstancePublished { id } => self
                    .entries
                    .get(&id)
                    .and_then(|e| e.info.label())
                    .map(Label::as_str),
                _ => None,
            };
            events.emit(self.port.id, at, kind, text);
        }
    }

    pub(super) fn request_event(
        &mut self, operation: Operation, target: Option<InstanceId>, accepted: bool,
    ) {
        self.emit(if accepted {
            EventKind::RequestAccepted { operation, target }
        } else {
            EventKind::RequestRejected { operation, target }
        });
    }

    pub(super) fn phase(&mut self, id: InstanceId, phase: InstanceStatus) {
        self.entries.get_mut(&id).expect("live instance").phase = phase;
        self.emit(EventKind::PhaseChanged { id, phase });
    }

    pub(super) fn snapshot(&self) -> RuntimeSnapshot {
        let mut usage = self.port.admission.usage();
        usage.instances = self.entries.len();
        let mut instances = Vec::with_capacity(usage.instances);
        for e in self.entries.values() {
            let execution = match &e.slot {
                Slot::Idle(_) => ExecutionSummary::Idle,
                Slot::Pending(_) => ExecutionSummary::Pending,
                Slot::Absent => ExecutionSummary::Absent,
                Slot::Active(active) => {
                    usage.internal_requests += usize::from(active.outstanding());
                    if e.residual() {
                        continue;
                    }
                    usage.active_work += 1;
                    active.summary()
                }
            };
            usage.pending_roots += e.queue.iter().filter(|p| p.is_root()).count();
            instances.push(InstanceSnapshot {
                info: e.info.clone(),
                status: e.phase,
                bindings: e
                    .bindings
                    .iter()
                    .map(|(alias, &id)| (alias.clone(), id))
                    .collect(),
                execution,
            });
        }
        RuntimeSnapshot {
            id: self.port.id,
            captured_at: self.now(),
            event_watermark: self
                .observation
                .as_ref()
                .map(ObservationProducer::watermark),
            usage,
            instances: instances.into_boxed_slice(),
        }
    }
}
