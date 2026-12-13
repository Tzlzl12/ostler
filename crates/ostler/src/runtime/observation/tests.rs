use super::*;
use futures::FutureExt;

// EO-T48. Set the initial counter only. The last valid attempt, overflow,
// and subsequent attempts all use the normal delivery path.
#[test]
fn exhausted_sequence_stops_emission_without_wrapping_or_changing_end() {
    let (mut tx, mut rx) = observation_channel(Default::default()).unwrap();
    {
        let mut delivery = tx.delivery.lock().unwrap();
        delivery.stats.attempted = u64::MAX - 1;
        delivery.stats.enqueued = u64::MAX - 1;
    }
    let mut emit = || {
        tx.emit(
            RuntimeId(1),
            Instant::now(),
            EventKind::RuntimeClosing,
            None,
        )
    };
    emit();
    assert_eq!(rx.recv().now_or_never().unwrap().unwrap().seq, u64::MAX);
    assert!(!rx.stats().saturated);
    emit();
    emit();
    assert!(rx.stats().saturated);
    assert_eq!(tx.watermark(), u64::MAX);
    assert_eq!(rx.stats().enqueued, u64::MAX);
    assert_eq!(rx.stats().dropped_full, 0);
    assert!(rx.recv().now_or_never().is_none());
    tx.finish(ObservationEnd::Normal);
    assert!(rx.recv().now_or_never().unwrap().is_none());
    assert_eq!(rx.stats().end, ObservationEnd::Normal);
}

// EO-T51. A boundary that bisects a multibyte code point must not round up.
#[test]
fn event_text_uses_only_the_remaining_bytes() {
    for (extra, expected, truncated) in [(0, "", true), (5, "中", true), (6, "中文", false)] {
        let (mut tx, mut rx) = observation_channel(ObservationOptions {
            max_event_bytes: MIN_EVENT_BYTES + extra,
            ..Default::default()
        })
        .unwrap();
        tx.emit(
            RuntimeId(1),
            Instant::now(),
            EventKind::RuntimeClosing,
            Some("中文"),
        );
        let event = rx.recv().now_or_never().unwrap().unwrap();
        assert_eq!(event.text.as_deref(), Some(expected));
        assert_eq!(event.truncated, truncated);
        assert_eq!(event.kind, EventKind::RuntimeClosing);
    }
}
