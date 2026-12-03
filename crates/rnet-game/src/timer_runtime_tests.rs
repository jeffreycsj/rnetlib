use crate::{GameRuntime, GameRuntimeConfig};
use std::time::Duration;

#[test]
fn one_heartbeat_drive_has_bounded_work_even_when_all_sessions_expire() {
    let runtime = GameRuntime::new(
        GameRuntimeConfig::production()
            .with_heartbeat(Duration::from_millis(1), Duration::from_millis(1)),
    )
    .unwrap();
    for session in 1..=1024 {
        runtime.track_session(session);
    }
    std::thread::sleep(Duration::from_millis(60));
    runtime.drive_heartbeats();
    let closed = runtime.heartbeat_metrics_snapshot().timeouts;
    assert!(
        closed > 0 && closed <= 256,
        "one timer drive processed {closed} sessions"
    );
    for _ in 0..4 {
        runtime.drive_heartbeats();
    }
    assert_eq!(runtime.heartbeat_metrics_snapshot().timeouts, 1024);
    assert!(runtime.heartbeat_trackers.lock().unwrap().is_empty());
}

#[test]
fn negotiation_expiry_batch_is_bounded_and_ready_sessions_have_no_timer() {
    use crate::{
        range_state::{Phase, RangeRuntimeState, RangeSession},
        GameProtocol,
    };
    use std::{collections::VecDeque, time::Instant};
    let mut state = RangeRuntimeState::with_buffer_limits(4096, 1024 * 1024);
    let now = Instant::now();
    for session in 1..=2048 {
        state.insert_session(
            session,
            RangeSession {
                endpoint: 1,
                protocol: GameProtocol::new(1, 1, 1),
                nonce: [7; 16],
                selected: Some(1),
                server_handle: session,
                old_session: None,
                server_resume: false,
                phase: if session <= 1024 {
                    Phase::ClientAwaitSelect
                } else {
                    Phase::ClientReady
                },
                deadline: now,
                next_retry: now,
                buffered: VecDeque::new(),
                buffered_bytes: 0,
            },
        );
    }
    let (retries, expired) = state.due_controls(now);
    assert!(retries.is_empty());
    assert!(
        expired.len() <= 256,
        "unbounded expiry scan: {}",
        expired.len()
    );
    let mut all = expired;
    for _ in 0..4 {
        all.extend(state.due_controls(now).1);
    }
    all.sort_unstable();
    assert_eq!(all, (1..=1024).collect::<Vec<_>>());
}

#[test]
fn server_clock_rate_trackers_never_enter_the_probe_timer_index() {
    let runtime = GameRuntime::new(GameRuntimeConfig::production()).unwrap();
    for session in 1..=1024 {
        runtime.track_clock_session(session, false);
    }
    assert!(runtime.clock_due.lock().unwrap().next().is_none());
    runtime.track_clock_session(2048, true);
    assert!(runtime.clock_due.lock().unwrap().next().is_some());
    runtime.forget_clock_session(2048);
    assert!(runtime.clock_due.lock().unwrap().next().is_none());
    runtime.stop(Duration::ZERO).unwrap();
    assert!(runtime.heartbeat_due.lock().unwrap().next().is_none());
}
