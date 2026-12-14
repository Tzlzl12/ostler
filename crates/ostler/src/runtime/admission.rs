use std::future::poll_fn;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use super::{AdmissionLimits, LimitResource, Rejection};

pub(super) struct Admission {
    inner: Arc<Inner>,
}

struct Inner {
    limits: AdmissionLimits,
    state: Mutex<State>,
}

/// Logical bytes, independent of Rust layout. Charge one fixed unit for
/// the envelope and each explicit identity, reference or structural item.
pub(crate) const UNIT: usize = 64;

pub(super) fn command_weight(items: usize, fields: &[usize]) -> Result<usize, Rejection> {
    let fixed = items
        .checked_add(1)
        .and_then(|n| n.checked_mul(UNIT))
        .ok_or(Rejection::CommandWeightOverflow)?;
    fields
        .iter()
        .copied()
        .try_fold(fixed, usize::checked_add)
        .ok_or(Rejection::CommandWeightOverflow)
}

#[derive(Default)]
struct State {
    closed: bool,
    requests: usize,
    request_bytes: usize,
    calls: usize,
    call_bytes: usize,
    waiter_count: usize,
    waiters: Vec<WaiterSlot>,
}

enum WaiterSlot {
    Vacant,
    Waiting(Option<Waker>),
}

impl State {
    fn take_wakers(&mut self) -> Vec<Waker> {
        self.waiters
            .iter_mut()
            .filter_map(|slot| match slot {
                WaiterSlot::Vacant => None,
                WaiterSlot::Waiting(waker) => waker.take(),
            })
            .collect()
    }
}

impl Admission {
    pub(super) fn usage(&self) -> super::UsageSnapshot {
        let state = self.inner.state.lock().unwrap();
        super::UsageSnapshot {
            external_requests: state.requests,
            external_request_bytes: state.request_bytes,
            external_calls: state.calls,
            external_call_bytes: state.call_bytes,
            ..Default::default()
        }
    }

    pub(super) fn new(limits: &AdmissionLimits) -> Self {
        Self {
            inner: Arc::new(Inner {
                limits: limits.clone(),
                state: Mutex::new(State::default()),
            }),
        }
    }

    pub(super) async fn acquire(&self, bytes: usize, call: bool) -> Result<Permit, Rejection> {
        let mut waiting = Waiting {
            inner: &self.inner,
            slot: None,
        };
        poll_fn(|cx| waiting.poll(cx, bytes, call)).await
    }

    pub(super) fn close(&self) {
        let wakers = {
            let mut state = self.inner.state.lock().unwrap();
            state.closed = true;
            state.take_wakers()
        };
        for waker in wakers {
            waker.wake();
        }
    }
}

struct Waiting<'a> {
    inner: &'a Arc<Inner>,
    slot: Option<usize>,
}

impl Waiting<'_> {
    fn poll(
        &mut self, cx: &Context<'_>, bytes: usize, call: bool,
    ) -> Poll<Result<Permit, Rejection>> {
        let waker = cx.waker().clone();
        let limits = &self.inner.limits;
        let mut state = self.inner.state.lock().unwrap();
        if state.closed {
            return Poll::Ready(Err(Rejection::Closing));
        }
        if bytes > limits.max_command_bytes {
            return Poll::Ready(Err(Rejection::CommandTooLarge(
                LimitResource::CommandBytes.violation(limits.max_command_bytes, bytes),
            )));
        }
        if call && limits.max_external_calls == 0 {
            return Poll::Ready(Err(Rejection::CallLimit(
                LimitResource::ExternalCalls.violation(0, 1),
            )));
        }
        if call && bytes > limits.max_external_call_bytes {
            return Poll::Ready(Err(Rejection::CommandTooLarge(
                LimitResource::ExternalCallBytes.violation(limits.max_external_call_bytes, bytes),
            )));
        }

        // The limits bound the counters, so remaining capacity is computed
        // without overflowing even for inputs supplied by the caller.
        let has_capacity = state.requests < limits.max_external_requests
            && bytes <= limits.max_external_request_bytes - state.request_bytes
            && (!call
                || (state.calls < limits.max_external_calls
                    && bytes <= limits.max_external_call_bytes - state.call_bytes));
        if has_capacity {
            state.requests += 1;
            state.request_bytes += bytes;
            if call {
                state.calls += 1;
                state.call_bytes += bytes;
            }
            return Poll::Ready(Ok(Permit {
                inner: Arc::clone(self.inner),
                bytes,
                call,
            }));
        }

        // Register under the same lock as the capacity check. A release takes
        // the waker but leaves the slot reserved until the Future finishes.
        let previous = if let Some(index) = self.slot {
            let WaiterSlot::Waiting(registered) = &mut state.waiters[index] else {
                unreachable!("registered admission waiter has a vacant slot");
            };
            registered.replace(waker)
        } else {
            if state.waiter_count == limits.max_admission_waiters {
                return Poll::Ready(Err(Rejection::AdmissionWaitFull(
                    LimitResource::AdmissionWaiters
                        .violation(limits.max_admission_waiters, state.waiter_count + 1),
                )));
            }
            let index = match state
                .waiters
                .iter()
                .position(|slot| matches!(slot, WaiterSlot::Vacant))
            {
                Some(index) => {
                    state.waiters[index] = WaiterSlot::Waiting(Some(waker));
                    index
                }
                None => {
                    if state.waiters.try_reserve(1).is_err() {
                        return Poll::Ready(Err(Rejection::CapacityUnavailable));
                    }
                    let index = state.waiters.len();
                    state.waiters.push(WaiterSlot::Waiting(Some(waker)));
                    index
                }
            };
            state.waiter_count += 1;
            self.slot = Some(index);
            None
        };
        drop(state);
        drop(previous);
        Poll::Pending
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if let Some(index) = self.slot {
            let mut state = self.inner.state.lock().unwrap();
            state.waiter_count -= 1;
            let slot = std::mem::replace(&mut state.waiters[index], WaiterSlot::Vacant);
            drop(state);
            drop(slot);
        }
    }
}

pub(super) struct Permit {
    inner: Arc<Inner>,
    bytes: usize,
    call: bool,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let wakers = {
            let mut state = self.inner.state.lock().unwrap();
            state.requests -= 1;
            state.request_bytes -= self.bytes;
            if self.call {
                state.calls -= 1;
                state.call_bytes -= self.bytes;
            }
            state.take_wakers()
        };
        for waker in wakers {
            waker.wake();
        }
    }
}
