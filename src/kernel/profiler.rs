//! Bounded lifecycle observations. This module never drives or calls back into a Kernel.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use super::{ArtifactId, InstanceId};
use crate::BindingTarget;

/// Storage limits independent of execution limits and instance diagnostic history.
#[derive(Clone, Copy, Debug)]
pub struct ProfileOptions {
    pub max_active: usize,
    pub max_completed: usize,
}

impl Default for ProfileOptions {
    fn default() -> Self {
        Self {
            max_active: 64,
            max_completed: 256,
        }
    }
}

/// A lifecycle boundary, not an instruction sample or a CPU accounting category.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ProfilePhase {
    Prepare,
    ConfigurationRead,
    ConfigurationValidate,
    Construct,
    EngineCreate,
    Configure,
    PackageLoad,
    ManifestRead,
    ManifestValidate,
    ComponentRead,
    Install,
    Compile,
    AbiValidate,
    /// Synchronous assembly and activation submission, not activation completion.
    EnableSubmit,
    Assemble,
    /// A bounded dependency marker; not a duration to add to other stages.
    Binding,
    CandidateSelection,
    DependencyExpansion,
    GraphValidate,
    Activate,
    QueueWait,
    LifecycleWait,
    ActivationValidate,
    /// Per-instance startup through Ready, excluding the batch publication wait.
    InstanceStart,
    Instantiate,
    Init,
    Ready,
    Publish,
    Rollback,
    Cleanup,
    Stop,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ProfileOutcome {
    Success,
    Failed,
    Cancelled,
    /// Owned work disappeared without a normal result (not a guest stop).
    Interrupted,
    Reused,
}

/// Planning uses candidate names; execution resolves them to incarnation IDs.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum ProfileProvider {
    Candidate(String),
    Instance(InstanceId),
}

/// Selected dependency. String labels are bounded and are not authoritative IDs.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ProfileBinding {
    pub alias: String,
    pub provider: ProfileProvider,
}

/// A retained observation. Names are truncated to at most 128 UTF-8 bytes.
///
/// `session` identifies a construction attempt, including unsuccessful attempts.
/// `operation` groups an explicitly observed operation and its child stages.
/// Parent records may have been evicted or dropped. Existing runtime IDs remain
/// diagnostic identities, not proof that an object is still queryable.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ProfileRecord {
    pub id: u64,
    pub session: u64,
    pub operation: u64,
    pub parent: Option<u64>,
    /// Submission cause, not temporal containment (the submitter may have ended).
    pub submitted_by: Option<u64>,
    pub kernel: Option<u64>,
    pub phase: ProfilePhase,
    pub artifact: Option<ArtifactId>,
    pub instance: Option<InstanceId>,
    pub name: Option<String>,
    pub binding: Option<ProfileBinding>,
    pub started: Duration,
    pub ended: Option<Duration>,
    pub outcome: Option<ProfileOutcome>,
}

impl ProfileRecord {
    /// Wall elapsed on a monotonic clock; async spans include unpolled intervals.
    pub fn elapsed(&self, at: Duration) -> Duration {
        self.ended.unwrap_or(at).saturating_sub(self.started)
    }
}

/// A consistent bounded copy, safe to render without holding any kernel lock.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ProfileSnapshot {
    pub captured_at: Duration,
    pub active: Vec<ProfileRecord>,
    /// In completion order, not record-ID order. This is not a cursor protocol.
    pub completed: Vec<ProfileRecord>,
    pub dropped: u64,
    pub evicted: u64,
}

/// Optional host-owned recorder. Clone before preparation to observe errors and
/// retain it after dropping the Kernel. Sharing across Kernels is supported;
/// sessions distinguish construction attempts even before a Kernel ID exists.
///
/// No payloads, full paths or error messages are captured. Recording and snapshots
/// use a short mutex; no host callbacks, exporters or background tasks run here.
#[derive(Clone, Debug)]
pub struct Profiler(Arc<Recorder>);

#[derive(Debug)]
struct Recorder {
    epoch: Instant,
    next: AtomicU64,
    options: ProfileOptions,
    state: Mutex<Records>,
}

#[derive(Debug, Default)]
struct Records {
    active: BTreeMap<u64, ProfileRecord>,
    completed: VecDeque<ProfileRecord>,
    dropped: u64,
    evicted: u64,
}

impl Profiler {
    pub fn new(options: ProfileOptions) -> Self {
        Self(Arc::new(Recorder {
            epoch: Instant::now(),
            next: AtomicU64::new(1),
            options,
            state: Mutex::new(Records::default()),
        }))
    }

    pub fn snapshot(&self) -> ProfileSnapshot {
        let state = self.0.lock();
        ProfileSnapshot {
            captured_at: self.0.epoch.elapsed(),
            active: state.active.values().cloned().collect(),
            completed: state.completed.iter().cloned().collect(),
            dropped: state.dropped,
            evicted: state.evicted,
        }
    }

    pub(super) fn session(&self) -> ProfileContext {
        ProfileContext {
            profiler: Some(self.clone()),
            session: self.0.next_id(),
            ..Default::default()
        }
    }
}

impl Default for Profiler {
    fn default() -> Self {
        Self::new(ProfileOptions::default())
    }
}

impl Recorder {
    fn lock(&self) -> MutexGuard<'_, Records> {
        // Observation must not propagate lock poisoning into lifecycle operations.
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn next_id(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }
}

/// Explicit context, independent of thread-local dispatchers and host executors.
#[derive(Clone, Debug, Default)]
pub(crate) struct ProfileContext {
    profiler: Option<Profiler>,
    session: u64,
    operation: u64,
    parent: Option<u64>,
    submitted_by: Option<u64>,
    kernel: Option<u64>,
}

impl ProfileContext {
    pub(crate) fn with_kernel(mut self, kernel: u64) -> Self {
        self.kernel = Some(kernel);
        self
    }

    pub(crate) fn detached(mut self) -> Self {
        self.parent = None;
        self.operation = 0;
        self.submitted_by = None;
        self
    }

    pub(crate) fn deferred(mut self) -> Self {
        self.submitted_by = self.parent;
        self.parent = None;
        self
    }

    pub(crate) fn begin(&self, phase: ProfilePhase) -> ProfileGuard {
        let Some(profiler) = &self.profiler else {
            return ProfileGuard::default();
        };
        let id = profiler.0.next_id();
        let operation = if self.operation == 0 {
            id
        } else {
            self.operation
        };
        let mut context = self.clone();
        context.operation = operation;
        context.parent = Some(id);
        context.submitted_by = None;
        let mut state = profiler.0.lock();
        let retained = state.active.len() < profiler.0.options.max_active;
        if retained {
            state.active.insert(
                id,
                ProfileRecord {
                    id,
                    session: self.session,
                    operation,
                    parent: self.parent,
                    kernel: self.kernel,
                    submitted_by: self.submitted_by,
                    phase,
                    artifact: None,
                    instance: None,
                    name: None,
                    binding: None,
                    started: profiler.0.epoch.elapsed(),
                    ended: None,
                    outcome: None,
                },
            );
        } else {
            state.dropped = state.dropped.saturating_add(1);
        }
        ProfileGuard {
            context,
            id: retained.then_some(id),
        }
    }

    pub(crate) fn measure<T, E>(
        &self, phase: ProfilePhase, work: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let guard = self.begin(phase);
        let result = work();
        guard.finish_result(&result);
        result
    }

    pub(crate) fn observe<T, E>(
        &self, phase: ProfilePhase, work: impl FnOnce(&ProfileContext) -> Result<T, E>,
    ) -> Result<T, E> {
        let guard = self.begin(phase);
        let result = work(&guard.context());
        guard.finish_result(&result);
        result
    }
}

/// Dropping an unfinished guard means interruption, never an inferred success.
#[derive(Default)]
pub(crate) struct ProfileGuard {
    context: ProfileContext,
    id: Option<u64>,
}

impl ProfileGuard {
    pub(crate) fn context(&self) -> ProfileContext {
        self.context.clone()
    }

    pub(crate) fn name(&self, name: &str) {
        self.update(|record| record.name = Some(bounded_name(name)));
    }

    pub(crate) fn artifact(&self, artifact: ArtifactId) {
        self.update(|record| record.artifact = Some(artifact));
    }

    pub(crate) fn binding(&self, consumer: &str, alias: &str, provider: &BindingTarget) {
        self.update(|record| {
            record.name = Some(bounded_name(consumer));
            record.binding = Some(ProfileBinding {
                alias: bounded_name(alias),
                provider: match provider {
                    BindingTarget::Batch(name) => ProfileProvider::Candidate(bounded_name(name)),
                    BindingTarget::Existing(id) => ProfileProvider::Instance(*id),
                },
            });
        });
    }

    pub(crate) fn instance(&self, instance: InstanceId, name: &str) {
        self.update(|record| {
            record.instance = Some(instance);
            record.name = Some(bounded_name(name));
        });
    }

    fn update(&self, work: impl FnOnce(&mut ProfileRecord)) {
        if let (Some(profiler), Some(id)) = (&self.context.profiler, self.id)
            && let Some(record) = profiler.0.lock().active.get_mut(&id)
        {
            work(record);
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
        self.close(outcome);
    }

    fn close(&mut self, outcome: ProfileOutcome) {
        let Some(id) = self.id.take() else {
            return;
        };
        let Some(profiler) = &self.context.profiler else {
            return;
        };
        let mut state = profiler.0.lock();
        if let Some(mut record) = state.active.remove(&id) {
            record.ended = Some(profiler.0.epoch.elapsed());
            record.outcome = Some(outcome);
            if profiler.0.options.max_completed == 0 {
                state.evicted = state.evicted.saturating_add(1);
                return;
            }
            if state.completed.len() == profiler.0.options.max_completed {
                state.completed.pop_front();
                state.evicted = state.evicted.saturating_add(1);
            }
            state.completed.push_back(record);
        }
    }
}

impl Drop for ProfileGuard {
    fn drop(&mut self) {
        self.close(ProfileOutcome::Interrupted);
    }
}

fn bounded_name(name: &str) -> String {
    let mut end = name.len().min(128);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_records_and_out_of_order_completion() {
        let profiler = Profiler::new(ProfileOptions {
            max_active: 2,
            max_completed: 1,
        });
        let context = profiler.session();
        let first = context.begin(ProfilePhase::Prepare);
        let second = first.context().begin(ProfilePhase::Construct);
        let dropped = context.begin(ProfilePhase::Stop);
        dropped.finish(ProfileOutcome::Success);
        assert_eq!(profiler.snapshot().dropped, 1);
        second.finish(ProfileOutcome::Failed);
        assert_eq!(profiler.snapshot().active.len(), 1);
        first.finish(ProfileOutcome::Success);
        let snapshot = profiler.snapshot();
        assert_eq!(snapshot.evicted, 1);
        assert_eq!(snapshot.completed[0].phase, ProfilePhase::Prepare);
        assert!(snapshot.active.is_empty());
    }

    #[test]
    fn names_zero_capacity_and_poison_are_observation_only() {
        assert!(bounded_name(&"界".repeat(100)).len() <= 128);
        let profiler = Profiler::new(ProfileOptions {
            max_active: 0,
            max_completed: 0,
        });
        profiler
            .session()
            .begin(ProfilePhase::Stop)
            .finish(ProfileOutcome::Success);
        assert_eq!(profiler.snapshot().dropped, 1);
        let recorder = profiler.0.clone();
        let _ = std::thread::spawn(move || {
            let _lock = recorder.state.lock().unwrap();
            panic!("poison recorder");
        })
        .join();
        assert_eq!(profiler.snapshot().dropped, 1);
    }
}
