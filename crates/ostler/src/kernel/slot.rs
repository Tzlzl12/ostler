//! Exclusive instance ownership and notification-based idle draining.

use std::{
    ops::{Deref, DerefMut},
    sync::Arc,
};

use async_lock::{Mutex as AsyncMutex, MutexGuard as AsyncMutexGuard};
use event_listener::Event;

use super::{HostProvider, state::Shared};
use crate::component::Guest;

pub(super) enum Backend {
    Wasm(Guest),
    Host(Box<dyn HostProvider>),
}

pub(super) type Slot = Arc<ExecutionSlot>;

/// Couples exclusive instance ownership to progress notification, not admission.
/// Notify only after unlocking: an awakened waiter must be able to retry.
pub(super) struct ExecutionSlot {
    backend: AsyncMutex<Option<Backend>>,
    changed: Arc<Event>,
}

pub(super) struct ExecutionGuard<'a> {
    guard: Option<AsyncMutexGuard<'a, Option<Backend>>>,
    changed: &'a Event,
}

impl ExecutionSlot {
    pub(super) fn new(changed: Arc<Event>, backend: Option<Backend>) -> Self {
        Self {
            backend: AsyncMutex::new(backend),
            changed,
        }
    }

    pub(super) async fn lock(&self) -> ExecutionGuard<'_> {
        ExecutionGuard {
            guard: Some(self.backend.lock().await),
            changed: &self.changed,
        }
    }

    pub(super) fn try_lock(&self) -> Option<ExecutionGuard<'_>> {
        self.backend.try_lock().map(|guard| ExecutionGuard {
            guard: Some(guard),
            changed: &self.changed,
        })
    }

    pub(super) fn is_idle(&self) -> bool {
        // A read-only drain probe must not notify its own progress listener.
        self.backend.try_lock().is_some()
    }
}

impl Deref for ExecutionGuard<'_> {
    type Target = Option<Backend>;

    fn deref(&self) -> &Self::Target {
        self.guard.as_deref().expect("live execution guard")
    }
}

impl DerefMut for ExecutionGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.guard.as_deref_mut().expect("live execution guard")
    }
}

impl Drop for ExecutionGuard<'_> {
    fn drop(&mut self) {
        drop(self.guard.take());
        self.changed.notify(usize::MAX);
    }
}

impl Shared {
    pub(super) async fn wait_idle(&self, slots: &[Slot]) {
        loop {
            let changed = self.changed.listen();
            if slots.iter().all(|slot| slot.is_idle()) {
                return;
            }
            changed.await;
        }
    }
}
