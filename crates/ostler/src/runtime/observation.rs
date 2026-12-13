//! A single Driver publishes committed facts. Only transport data crosses
//! this boundary, and the receiver never owns a Runtime control handle.
use super::{EventKind, RuntimeId};
use std::{
    collections::VecDeque,
    fmt,
    future::poll_fn,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex},
    task::{Poll, Waker},
    time::Instant,
};

/// Logical charge for all fixed event fields, independent of Rust layout.
/// Only the optional UTF-8 text is charged in addition to this amount.
pub const MIN_EVENT_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObservationLevel {
    Basic,
    Detailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObservationOptions {
    pub capacity: usize,
    pub max_event_bytes: usize,
    pub level: ObservationLevel,
}

impl Default for ObservationOptions {
    fn default() -> Self {
        Self {
            capacity: 256,
            max_event_bytes: 2048,
            level: ObservationLevel::Basic,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ObservationError {
    #[error("observation capacity must be positive")]
    ZeroCapacity,
    #[error("event budget must allow at least {MIN_EVENT_BYTES} bytes")]
    EventTooSmall,
    #[error("observation buffer exceeds platform limits or could not be allocated")]
    CapacityUnavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// Attempt number, starting at one. Gaps indicate lost events.
    pub seq: u64,
    pub runtime: RuntimeId,
    /// Commit time on the Runtime clock.
    pub at: Instant,
    pub kind: EventKind,
    pub text: Option<Box<str>>,
    pub truncated: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ObservationEnd {
    #[default]
    Active,
    Normal,
    Interrupted,
    FatalKnown,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeliveryStats {
    pub attempted: u64,
    pub enqueued: u64,
    pub dropped_full: u64,
    /// An attempt could no longer be numbered. No further events are sent.
    pub saturated: bool,
    pub end: ObservationEnd,
}

struct Delivery {
    queue: VecDeque<Event>,
    stats: DeliveryStats,
    connected: bool,
    waiter: Option<Waker>,
}

/// Move this endpoint into a single RuntimeConfig to enable observation.
pub struct ObservationProducer {
    options: ObservationOptions,
    delivery: Arc<Mutex<Delivery>>,
}

pub struct ObservationReceiver {
    delivery: Arc<Mutex<Delivery>>,
}

impl fmt::Debug for ObservationProducer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObservationProducer")
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for ObservationReceiver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObservationReceiver")
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

pub fn observation_channel(
    options: ObservationOptions,
) -> Result<(ObservationProducer, ObservationReceiver), ObservationError> {
    if options.capacity == 0 {
        return Err(ObservationError::ZeroCapacity);
    }
    if options.max_event_bytes < MIN_EVENT_BYTES {
        return Err(ObservationError::EventTooSmall);
    }
    if options.max_event_bytes > isize::MAX as usize {
        return Err(ObservationError::CapacityUnavailable);
    }
    let mut queue = VecDeque::new();
    queue
        .try_reserve_exact(options.capacity)
        .map_err(|_| ObservationError::CapacityUnavailable)?;
    let delivery = Arc::new(Mutex::new(Delivery {
        queue,
        stats: DeliveryStats::default(),
        connected: true,
        waiter: None,
    }));
    Ok((
        ObservationProducer {
            options,
            delivery: delivery.clone(),
        },
        ObservationReceiver { delivery },
    ))
}

impl ObservationProducer {
    pub(super) fn detailed(&self) -> bool {
        self.options.level == ObservationLevel::Detailed && self.delivery.lock().unwrap().connected
    }

    pub(super) fn watermark(&self) -> u64 {
        self.delivery.lock().unwrap().stats.attempted
    }

    /// Text is limited to a public label or a trusted diagnostic. Never pass
    /// guest data, a source chain or arbitrary formatted errors here.
    pub(super) fn emit(
        &mut self, runtime: RuntimeId, at: Instant, kind: EventKind, text: Option<&str>,
    ) {
        if self.options.level == ObservationLevel::Basic && kind.detailed() {
            return;
        }
        let mut delivery = self.delivery.lock().unwrap();
        if !delivery.connected || delivery.stats.end != ObservationEnd::Active {
            return;
        }
        let Some(seq) = delivery.stats.attempted.checked_add(1) else {
            delivery.stats.saturated = true;
            return;
        };
        delivery.stats.attempted = seq;
        // Both outcome counts are bounded by the checked attempt count.
        if delivery.queue.len() == self.options.capacity {
            delivery.stats.dropped_full += 1;
            return;
        }
        let budget = self.options.max_event_bytes - MIN_EVENT_BYTES;
        delivery.queue.push_back(Event {
            seq,
            runtime,
            at,
            kind,
            text: text.map(|s| s[..s.floor_char_boundary(budget)].into()),
            truncated: text.is_some_and(|s| s.len() > budget),
        });
        delivery.stats.enqueued += 1;
        let waiter = delivery.waiter.take();
        drop(delivery);
        notify(waiter);
    }

    pub(super) fn finish(&mut self, end: ObservationEnd) {
        let mut delivery = self.delivery.lock().unwrap();
        if delivery.stats.end != ObservationEnd::Active {
            return;
        }
        delivery.stats.end = end;
        let waiter = delivery.waiter.take();
        drop(delivery);
        notify(waiter);
    }
}

impl Drop for ObservationProducer {
    fn drop(&mut self) {
        self.finish(ObservationEnd::Interrupted);
    }
}

// A receiver's executor can provide a custom Waker. Its panic must not
// unwind the Driver, including during forced teardown.
fn notify(waiter: Option<Waker>) {
    if let Some(waiter) = waiter
        && let Err(payload) = catch_unwind(AssertUnwindSafe(|| waiter.wake()))
        && let Err(second) = catch_unwind(AssertUnwindSafe(|| drop(payload)))
        && let Err(last) = catch_unwind(AssertUnwindSafe(|| drop(second)))
    {
        // Bound recursively panicking payload destruction as in the Native boundary.
        std::mem::forget(last);
    }
}

impl ObservationReceiver {
    pub fn stats(&self) -> DeliveryStats {
        self.delivery.lock().unwrap().stats
    }

    /// Drains queued events before returning None. Check stats().end for the
    /// reason the stream ended. Cancelling a pending receive consumes nothing.
    pub async fn recv(&mut self) -> Option<Event> {
        let mut registration = Registration {
            delivery: &self.delivery,
            waiting: false,
        };
        poll_fn(|cx| {
            // Clone and drop custom Wakers outside the transport lock.
            let waker = cx.waker().clone();
            let mut delivery = registration.delivery.lock().unwrap();
            if let Some(event) = delivery.queue.pop_front() {
                return Poll::Ready(Some(event));
            }
            if delivery.stats.end != ObservationEnd::Active {
                return Poll::Ready(None);
            }
            let previous = delivery.waiter.replace(waker);
            registration.waiting = true;
            drop(delivery);
            drop(previous);
            Poll::Pending
        })
        .await
    }
}

// Exclusive recv guarantees cancellation can only remove its own registration.
struct Registration<'a> {
    delivery: &'a Mutex<Delivery>,
    waiting: bool,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        if self.waiting {
            let waiter = self.delivery.lock().unwrap().waiter.take();
            drop(waiter);
        }
    }
}

impl Drop for ObservationReceiver {
    fn drop(&mut self) {
        let mut delivery = self.delivery.lock().unwrap();
        delivery.connected = false;
        let queue = std::mem::take(&mut delivery.queue);
        let waiter = delivery.waiter.take();
        drop(delivery);
        drop(waiter);
        drop(queue);
    }
}

#[cfg(test)]
mod tests;
