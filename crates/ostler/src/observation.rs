//! Per-operation tracing context layered over the optional, pure bounded recorder.
//!
//! Subscribers run synchronously. They must not re-enter or wait for the Kernel;
//! this is diagnostic instrumentation, not a subscriber fault-isolation boundary.

use std::{
    fmt::{self, Write as _},
    future::Future,
    pin::Pin,
    task::{Context, Poll},
    time::Instant,
};

use pin_project_lite::pin_project;
use tracing::{
    Dispatch, Instrument, Span,
    instrument::{Instrumented, WithDispatch, WithSubscriber},
};

use crate::{
    ArtifactId, BindingTarget, Error, InstanceId,
    profiler::{ProfileContext, ProfileOutcome, ProfilePhase, ProfileTicket},
};

#[derive(Clone, Debug)]
pub(crate) struct ObservationContext {
    profile: ProfileContext,
    dispatch: Dispatch,
    parent: Span,
    follows: Option<Span>,
}

impl Default for ObservationContext {
    fn default() -> Self {
        Self::capture(ProfileContext::default())
    }
}

impl ObservationContext {
    pub(crate) fn capture(profile: ProfileContext) -> Self {
        Self {
            profile,
            dispatch: tracing::dispatcher::get_default(Clone::clone),
            parent: Span::current(),
            follows: None,
        }
    }

    pub(crate) fn recording(&self) -> ProfileContext {
        self.profile.clone()
    }

    pub(crate) fn with_kernel(mut self, kernel: u64) -> Self {
        self.profile = self.profile.with_kernel(kernel);
        self
    }

    pub(crate) fn deferred(mut self) -> Self {
        self.profile = self.profile.deferred();
        self.follows = Some(self.parent);
        self.parent = Span::none();
        self
    }

    pub(crate) fn begin(&self, phase: ProfilePhase) -> StageGuard {
        let ticket = self.profile.begin(phase);
        let profile = ticket.context();
        self.stage(phase_name(phase), profile, Some(ticket))
    }

    fn stage(
        &self, phase: &'static str, profile: ProfileContext, ticket: Option<ProfileTicket>,
    ) -> StageGuard {
        let span = tracing::dispatcher::with_default(&self.dispatch, || {
            let span = tracing::debug_span!(
                target: "ostler", parent: &self.parent, "ostler.stage",
                phase,
                kernel = profile.kernel(),
                name = tracing::field::Empty,
                artifact = tracing::field::Empty,
                instance = tracing::field::Empty,
                binding = tracing::field::Empty,
                provider = tracing::field::Empty,
                capability = tracing::field::Empty,
                method = tracing::field::Empty,
                depth = tracing::field::Empty,
                payload_bytes = tracing::field::Empty,
            );
            if let Some(follows) = &self.follows {
                span.follows_from(follows.id());
            }
            span
        });
        let started = (!span.is_disabled()).then(Instant::now);
        StageGuard {
            context: Self {
                profile,
                dispatch: self.dispatch.clone(),
                parent: if span.is_disabled() {
                    // Filtering a deferred stage must not erase its submitter.
                    self.follows.as_ref().unwrap_or(&self.parent).clone()
                } else {
                    span
                },
                follows: None,
            },
            ticket,
            phase,
            started,
            completed: false,
        }
    }

    pub(crate) fn measure<T, E>(
        &self, phase: ProfilePhase, work: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let guard = self.begin(phase);
        let result = guard.scope(work);
        guard.finish_result(&result);
        result
    }

    pub(crate) fn observe<T, E>(
        &self, phase: ProfilePhase, work: impl FnOnce(&ObservationContext) -> Result<T, E>,
    ) -> Result<T, E> {
        let guard = self.begin(phase);
        let result = guard.scope(|| work(&guard.context));
        guard.finish_result(&result);
        result
    }
}

pub(crate) struct StageGuard {
    context: ObservationContext,
    ticket: Option<ProfileTicket>,
    phase: &'static str,
    started: Option<Instant>,
    completed: bool,
}

impl StageGuard {
    pub(crate) fn trace(phase: &'static str) -> Self {
        let context = ObservationContext::default();
        context.stage(phase, ProfileContext::default(), None)
    }

    pub(crate) fn context(&self) -> ObservationContext {
        self.context.clone()
    }

    pub(crate) fn scope<R>(&self, work: impl FnOnce() -> R) -> R {
        tracing::dispatcher::with_default(&self.context.dispatch, || {
            self.context.parent.in_scope(work)
        })
    }

    pub(crate) fn instrument<F: Future>(
        &self, future: F,
    ) -> impl Future<Output = F::Output> + use<F> {
        ObservedFuture {
            inner: Some(
                future
                    .instrument(self.context.parent.clone())
                    .with_subscriber(self.context.dispatch.clone()),
            ),
            dispatch: self.context.dispatch.clone(),
            span: self.context.parent.clone(),
        }
    }

    pub(crate) fn name(&self, name: &str) {
        if let Some(ticket) = &self.ticket {
            ticket.name(name);
        }
        self.record_label("name", name);
    }

    pub(crate) fn artifact(&self, artifact: ArtifactId) {
        if let Some(ticket) = &self.ticket {
            ticket.artifact(artifact);
        }
        if self.started.is_some() {
            self.context
                .parent
                .record("artifact", tracing::field::debug(artifact));
        }
    }

    pub(crate) fn instance(&self, instance: InstanceId, name: &str) {
        if let Some(ticket) = &self.ticket {
            ticket.instance(instance, name);
        }
        if self.started.is_some() {
            self.context
                .parent
                .record("instance", tracing::field::debug(instance));
        }
        self.record_label("name", name);
    }

    pub(crate) fn binding(&self, consumer: &str, alias: &str, provider: &BindingTarget) {
        if let Some(ticket) = &self.ticket {
            ticket.binding(consumer, alias, provider);
        }
        self.record_label("name", consumer);
        self.record_label("binding", alias);
        match provider {
            BindingTarget::Batch(name) => self.record_label("provider", name),
            BindingTarget::Existing(id) if self.started.is_some() => {
                self.context
                    .parent
                    .record("provider", tracing::field::debug(id));
            }
            BindingTarget::Existing(_) => {}
        }
    }

    pub(crate) fn call(
        &self, instance: InstanceId, capability: &str, method: &str, depth: usize,
        payload_bytes: usize,
    ) {
        if self.started.is_some() {
            self.context
                .parent
                .record("instance", tracing::field::debug(instance));
            self.context.parent.record("depth", depth);
            self.context.parent.record("payload_bytes", payload_bytes);
        }
        self.record_label("capability", capability);
        self.record_label("method", method);
    }

    fn record_label(&self, field: &'static str, value: &str) {
        if self.started.is_some() {
            self.context
                .parent
                .record(field, tracing::field::display(Label(value)));
        }
    }

    pub(crate) fn finish_result<T, E>(self, result: &Result<T, E>) {
        self.finish(if result.is_ok() {
            ProfileOutcome::Success
        } else {
            ProfileOutcome::Failed
        });
    }

    pub(crate) fn finish(mut self, outcome: ProfileOutcome) {
        self.close(outcome, None);
    }

    pub(crate) fn finish_runtime<T>(mut self, result: &crate::Result<T>) {
        let outcome = match result {
            Ok(_) => ProfileOutcome::Success,
            Err(Error::Cancelled) => ProfileOutcome::Cancelled,
            Err(_) => ProfileOutcome::Failed,
        };
        self.close(outcome, result.as_ref().err());
    }

    pub(crate) fn finish_cleanup<T>(self, instance: InstanceId, result: &crate::Result<T>) {
        if let Err(error) = result
            && !matches!(
                error,
                Error::Fault { .. } | Error::HasConsumers(_) | Error::UnknownInstance
            )
        {
            self.scope(|| {
                tracing::warn!(target: "ostler", phase = self.phase,
                    ?instance, error_kind = error_kind(error), "guest cleanup failed");
            });
        }
        self.finish_runtime(result);
    }

    fn close(&mut self, outcome: ProfileOutcome, error: Option<&Error>) {
        if self.completed {
            return;
        }
        self.completed = true;
        let elapsed_us = self
            .started
            .map(|start| start.elapsed().as_micros().min(u64::MAX as u128) as u64);
        // Never invoke a subscriber while the recorder mutex is held.
        if let Some(ticket) = self.ticket.take() {
            ticket.finish(outcome);
        }
        self.scope(|| {
            let error_kind = error.map(error_kind);
            let outcome = outcome_name(outcome);
            if let Some(Error::Fault { instance, kind, .. }) = error {
                tracing::warn!(target: "ostler", parent: &self.context.parent,
                    phase = self.phase, outcome, elapsed_us, error_kind,
                    ?instance, ?kind, "guest execution faulted");
            } else if elapsed_us.is_some() {
                tracing::debug!(target: "ostler", parent: &self.context.parent,
                    phase = self.phase, outcome, elapsed_us, error_kind, "stage completed");
            }
        });
    }
}

impl Drop for StageGuard {
    fn drop(&mut self) {
        self.close(ProfileOutcome::Interrupted, None);
        let span = std::mem::replace(&mut self.context.parent, Span::none());
        tracing::dispatcher::with_default(&self.context.dispatch, || drop(span));
    }
}

// Instrument/WithSubscriber restore context per poll. An explicit outer owner also
// restores it when cancellation drops the future without another poll.
pin_project! {
    struct ObservedFuture<F> {
        #[pin]
        inner: Option<WithDispatch<Instrumented<F>>>,
        dispatch: Dispatch,
        span: Span,
    }

    impl<F> PinnedDrop for ObservedFuture<F> {
        fn drop(this: Pin<&mut Self>) {
            let mut this = this.project();
            let span = std::mem::replace(this.span, Span::none());
            tracing::dispatcher::with_default(this.dispatch, || {
                span.in_scope(|| this.inner.set(None));
                drop(span);
            });
        }
    }
}

impl<F: Future> Future for ObservedFuture<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.project()
            .inner
            .as_pin_mut()
            .expect("live observed future")
            .poll(cx)
    }
}

struct Label<'a>(&'a str);

impl fmt::Display for Label<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut written = 0;
        for character in self.0.chars() {
            let escaped = character.escape_debug();
            let bytes: usize = escaped.clone().map(char::len_utf8).sum();
            if written + bytes > 128 {
                break;
            }
            for escaped in escaped {
                formatter.write_char(escaped)?;
            }
            written += bytes;
        }
        Ok(())
    }
}

fn phase_name(phase: ProfilePhase) -> &'static str {
    match phase {
        ProfilePhase::Prepare => "Prepare",
        ProfilePhase::ConfigurationRead => "ConfigurationRead",
        ProfilePhase::ConfigurationValidate => "ConfigurationValidate",
        ProfilePhase::Construct => "Construct",
        ProfilePhase::EngineCreate => "EngineCreate",
        ProfilePhase::Configure => "Configure",
        ProfilePhase::PackageLoad => "PackageLoad",
        ProfilePhase::ManifestRead => "ManifestRead",
        ProfilePhase::ManifestValidate => "ManifestValidate",
        ProfilePhase::ComponentRead => "ComponentRead",
        ProfilePhase::Install => "Install",
        ProfilePhase::Compile => "Compile",
        ProfilePhase::AbiValidate => "AbiValidate",
        ProfilePhase::EnableSubmit => "EnableSubmit",
        ProfilePhase::Assemble => "Assemble",
        ProfilePhase::Binding => "Binding",
        ProfilePhase::CandidateSelection => "CandidateSelection",
        ProfilePhase::DependencyExpansion => "DependencyExpansion",
        ProfilePhase::GraphValidate => "GraphValidate",
        ProfilePhase::Activate => "Activate",
        ProfilePhase::QueueWait => "QueueWait",
        ProfilePhase::LifecycleWait => "LifecycleWait",
        ProfilePhase::ActivationValidate => "ActivationValidate",
        ProfilePhase::InstanceStart => "InstanceStart",
        ProfilePhase::Instantiate => "Instantiate",
        ProfilePhase::Init => "Init",
        ProfilePhase::Ready => "Ready",
        ProfilePhase::Publish => "Publish",
        ProfilePhase::Rollback => "Rollback",
        ProfilePhase::Cleanup => "Cleanup",
        ProfilePhase::Stop => "Stop",
    }
}

fn outcome_name(outcome: ProfileOutcome) -> &'static str {
    match outcome {
        ProfileOutcome::Success => "success",
        ProfileOutcome::Failed => "failed",
        ProfileOutcome::Cancelled => "cancelled",
        ProfileOutcome::Interrupted => "interrupted",
        ProfileOutcome::Reused => "reused",
    }
}

fn error_kind(error: &Error) -> &'static str {
    match error {
        Error::InvalidLimits(_) => "invalid_limits",
        Error::InvalidPolicy(_) => "invalid_policy",
        Error::BehaviorDenied { .. } => "behavior_denied",
        Error::InvalidManifest(_) => "invalid_manifest",
        Error::ComponentCompile(_) => "component_compile",
        Error::ComponentAbiMismatch(_) => "component_abi_mismatch",
        Error::Runtime(_) => "runtime",
        Error::UnknownArtifact => "unknown_artifact",
        Error::ArtifactInUse { .. } => "artifact_in_use",
        Error::UnknownInstance => "unknown_instance",
        Error::DuplicateInstance(_) => "duplicate_instance",
        Error::MissingDependency { .. } => "missing_dependency",
        Error::NotBound(_) => "not_bound",
        Error::UnknownCommand { .. } => "unknown_command",
        Error::Incompatible(_) => "incompatible",
        Error::Cycle(_) => "cycle",
        Error::HasConsumers(_) => "has_consumers",
        Error::NotReady => "not_ready",
        Error::Revoked => "revoked",
        Error::Busy => "busy",
        Error::Reentrant => "reentrant",
        Error::QueueFull => "queue_full",
        Error::PayloadTooLarge { .. } => "payload_too_large",
        Error::RemotePayloadTooLarge => "remote_payload_too_large",
        Error::ResourceLimit(_) => "resource_limit",
        Error::Cancelled => "cancelled",
        Error::DeadlineExceeded => "deadline_exceeded",
        Error::DriverDropped => "driver_dropped",
        Error::Application(_) => "application",
        Error::Fault { .. } => "fault",
        Error::ActivationFailed { .. } => "activation_failed",
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use tracing_subscriber::{Layer, layer::SubscriberExt};

    use super::*;
    use crate::Profiler;

    struct SnapshotOnEvent {
        profiler: Profiler,
        events: Arc<AtomicUsize>,
    }

    impl<S: tracing::Subscriber> Layer<S> for SnapshotOnEvent {
        fn on_event(
            &self, _event: &tracing::Event<'_>, _context: tracing_subscriber::layer::Context<'_, S>,
        ) {
            // This callback must not run under the recorder's mutex.
            let snapshot = self.profiler.snapshot();
            assert!(snapshot.active.is_empty());
            assert_eq!(snapshot.completed.len(), 1);
            self.events.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn completion_is_recorded_before_event_even_while_context_retains_span() {
        let profiler = Profiler::default();
        let events = Arc::new(AtomicUsize::new(0));
        let subscriber = tracing_subscriber::registry().with(SnapshotOnEvent {
            profiler: profiler.clone(),
            events: events.clone(),
        });
        let dispatch = Dispatch::new(subscriber);
        let guard = tracing::dispatcher::with_default(&dispatch, || {
            ObservationContext::capture(profiler.session()).begin(ProfilePhase::Prepare)
        });
        let retained_context = guard.context();
        guard.finish(ProfileOutcome::Success);
        let snapshot = profiler.snapshot();
        assert!(snapshot.active.is_empty());
        assert_eq!(snapshot.completed.len(), 1);
        assert_eq!(snapshot.completed[0].outcome, Some(ProfileOutcome::Success));
        assert_eq!(events.load(Ordering::Relaxed), 1);
        drop(retained_context);
    }
}
