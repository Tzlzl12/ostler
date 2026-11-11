//! Exclusive guest ownership and notification-based idle draining.

use std::{
    ops::{Deref, DerefMut},
    sync::Arc,
};

use async_lock::{Mutex as AsyncMutex, MutexGuard as AsyncMutexGuard};
use event_listener::Event;

use super::state::Shared;
use crate::component::Guest;

pub(super) type Slot = Arc<GuestSlot>;

/// Couples exclusive guest ownership to progress notification, not admission.
/// Notify only after unlocking: an awakened waiter must be able to retry.
pub(super) struct GuestSlot {
    guest: AsyncMutex<Option<Guest>>,
    changed: Arc<Event>,
}

pub(super) struct GuestGuard<'a> {
    guard: Option<AsyncMutexGuard<'a, Option<Guest>>>,
    changed: &'a Event,
}

impl GuestSlot {
    pub(super) fn new(changed: Arc<Event>) -> Self {
        Self {
            guest: AsyncMutex::new(None),
            changed,
        }
    }

    pub(super) async fn lock(&self) -> GuestGuard<'_> {
        GuestGuard {
            guard: Some(self.guest.lock().await),
            changed: &self.changed,
        }
    }

    pub(super) fn try_lock(&self) -> Option<GuestGuard<'_>> {
        self.guest.try_lock().map(|guard| GuestGuard {
            guard: Some(guard),
            changed: &self.changed,
        })
    }

    pub(super) fn is_idle(&self) -> bool {
        // A read-only drain probe must not notify its own progress listener.
        self.guest.try_lock().is_some()
    }
}

impl Deref for GuestGuard<'_> {
    type Target = Option<Guest>;

    fn deref(&self) -> &Self::Target {
        self.guard.as_deref().expect("live guest guard")
    }
}

impl DerefMut for GuestGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.guard.as_deref_mut().expect("live guest guard")
    }
}

impl Drop for GuestGuard<'_> {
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
