use crate::outbound_queue as mpsc;
use crate::state::SessionTarget;
use crate::{NetworkRuntime, RuntimeConfig};
use rnet_core::{ErrorCode, Event, EventType};
use std::time::Duration;

#[test]
fn writable_recovers_from_full_write_and_event_queues_once() {
    let runtime = NetworkRuntime::new(RuntimeConfig {
        worker_threads: 1,
        event_queue_capacity: 1,
        ..RuntimeConfig::production()
    })
    .unwrap();
    runtime.poll_events(1, Duration::ZERO);
    let (sender, mut receiver) = mpsc::channel(1);
    let session = runtime.insert_session(77, SessionTarget::Tcp(sender));
    runtime.send(session, b"first").unwrap();
    for _ in 0..4 {
        assert_eq!(
            runtime.send(session, b"retry").unwrap_err().code(),
            ErrorCode::WouldBlock
        );
    }
    assert!(runtime.poll_events(1, Duration::ZERO).is_empty());
    drop(receiver.try_recv().unwrap());
    runtime
        .shared
        .events
        .try_push(Event::simple(EventType::Message))
        .unwrap();
    let events = runtime.poll_events(1, Duration::ZERO);
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].event_type,
        EventType::Writable,
        "full event queue swallowed recovery hint"
    );
    assert_eq!(events[0].session, session);
    assert_eq!(
        runtime.poll_events(1, Duration::ZERO)[0].event_type,
        EventType::Message
    );
    assert!(
        runtime.poll_events(1, Duration::ZERO).is_empty(),
        "duplicate hint without new backpressure"
    );
    runtime.send(session, b"retry").unwrap();
    runtime.stop(Duration::ZERO).unwrap();
}

#[test]
fn retired_session_never_emits_a_delayed_writable() {
    let runtime = NetworkRuntime::new(RuntimeConfig {
        worker_threads: 1,
        ..RuntimeConfig::production()
    })
    .unwrap();
    runtime.poll_events(1, Duration::ZERO);
    let (sender, mut receiver) = mpsc::channel(1);
    let session = runtime.insert_session(77, SessionTarget::Tcp(sender));
    runtime.send(session, b"first").unwrap();
    assert_eq!(
        runtime.send(session, b"retry").unwrap_err().code(),
        ErrorCode::WouldBlock
    );
    runtime
        .close_session(session, ErrorCode::Cancelled)
        .unwrap();
    drop(receiver.try_recv().unwrap());
    assert!(!runtime
        .poll_events(32, Duration::ZERO)
        .iter()
        .any(|e| e.event_type == EventType::Writable));
    runtime.stop(Duration::ZERO).unwrap();
}

#[test]
fn writable_waits_for_byte_reservation_release_and_preserves_open_order() {
    let runtime = NetworkRuntime::new(RuntimeConfig {
        worker_threads: 1,
        max_runtime_queued_bytes: 25,
        max_session_queued_bytes: 25,
        ..RuntimeConfig::production()
    })
    .unwrap();
    runtime.poll_events(1, Duration::ZERO);
    let (sender, mut receiver) = mpsc::channel(4);
    let session = runtime.insert_session(77, SessionTarget::Tcp(sender));
    runtime
        .shared
        .sessions
        .lock()
        .unwrap()
        .get_mut(session)
        .unwrap()
        .opened_observed = false;
    runtime.send(session, b"first").unwrap();
    assert_eq!(
        runtime.send(session, b"retry").unwrap_err().code(),
        ErrorCode::WouldBlock
    );
    let in_flight = receiver.try_recv().unwrap();
    assert!(
        runtime.poll_events(1, Duration::ZERO).is_empty(),
        "worker pickup must retain bytes"
    );
    drop(in_flight);
    assert!(
        runtime.poll_events(1, Duration::ZERO).is_empty(),
        "hint cannot precede open"
    );
    let mut opened = Event::simple(EventType::SessionOpened);
    opened.session = session;
    opened.endpoint = 77;
    runtime.shared.events.try_push(opened).unwrap();
    assert_eq!(
        runtime.poll_events(1, Duration::ZERO)[0].event_type,
        EventType::SessionOpened
    );
    assert_eq!(
        runtime.poll_events(1, Duration::ZERO)[0].event_type,
        EventType::Writable
    );
    runtime.stop(Duration::ZERO).unwrap();
}

#[test]
fn waiting_poll_notices_capacity_return_without_a_worker_event() {
    let runtime = NetworkRuntime::new(RuntimeConfig {
        worker_threads: 1,
        ..RuntimeConfig::production()
    })
    .unwrap();
    runtime.poll_events(1, Duration::ZERO);
    let (sender, mut receiver) = mpsc::channel(1);
    let session = runtime.insert_session(77, SessionTarget::Tcp(sender));
    runtime.send(session, b"first").unwrap();
    assert_eq!(
        runtime.send(session, b"retry").unwrap_err().code(),
        ErrorCode::WouldBlock
    );
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(20));
            drop(receiver.try_recv().unwrap());
        });
        let events = runtime.poll_events(1, Duration::from_secs(1));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event_type, EventType::Writable);
    });
    runtime.stop(Duration::ZERO).unwrap();
}
