//! Waiting observes an operation; the kernel owns its execution.

use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use event_listener::Event;
use futures::channel::oneshot;

use crate::{Error, Result};

const QUEUED: u8 = 0;
const STARTED: u8 = 1;
const FINISHED: u8 = 2;
const CANCELLED: u8 = 3;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CancelResult {
    QueuedCancelled,
    AlreadyStarted,
    Finished,
}

/// Dropping this observer does not cancel or drop the kernel-owned work.
pub struct Operation<T> {
    control: Arc<Control>,
    receiver: oneshot::Receiver<Result<T>>,
}

impl<T> std::fmt::Debug for Operation<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = match self.control.state.load(Ordering::Acquire) {
            QUEUED => "queued",
            STARTED => "started",
            CANCELLED => "cancellation requested",
            _ => "finished",
        };
        f.debug_struct("Operation")
            .field("state", &state)
            .finish_non_exhaustive()
    }
}

impl<T> Operation<T> {
    /// Only queued work can be cancelled in this profile. Already-started work
    /// continues under its execution budget and retains its original ownership.
    pub fn cancel(&self) -> CancelResult {
        match self.control.state.compare_exchange(
            QUEUED,
            CANCELLED,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => {
                self.control.changed.notify(usize::MAX);
                CancelResult::QueuedCancelled
            }
            Err(CANCELLED) => CancelResult::QueuedCancelled,
            Err(STARTED) => CancelResult::AlreadyStarted,
            Err(_) => CancelResult::Finished,
        }
    }

    /// The host must continue driving its kernel while waiting.
    pub async fn wait(self) -> Result<T> {
        self.receiver.await.unwrap_or(Err(Error::DriverDropped))
    }
}

pub(crate) struct Completion<T> {
    control: Arc<Control>,
    sender: Option<oneshot::Sender<Result<T>>>,
}

struct Control {
    state: AtomicU8,
    changed: Arc<Event>,
}

impl<T> Completion<T> {
    pub(crate) fn pair(changed: Arc<Event>) -> (Operation<T>, Self) {
        let control = Arc::new(Control {
            state: AtomicU8::new(QUEUED),
            changed,
        });
        let (sender, receiver) = oneshot::channel();
        (
            Operation {
                control: control.clone(),
                receiver,
            },
            Self {
                control,
                sender: Some(sender),
            },
        )
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.control.state.load(Ordering::Acquire) == CANCELLED
    }

    pub(crate) fn start(&self) -> bool {
        self.control
            .state
            .compare_exchange(QUEUED, STARTED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub(crate) fn finish(&mut self, result: Result<T>) {
        self.control.state.store(FINISHED, Ordering::Release);
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(result);
        }
    }
}

impl<T> Drop for Completion<T> {
    fn drop(&mut self) {
        // Closing the result channel reports DriverDropped; cancellation must
        // no longer claim that work whose owner vanished is still queued.
        self.control.state.store(FINISHED, Ordering::Release);
    }
}
