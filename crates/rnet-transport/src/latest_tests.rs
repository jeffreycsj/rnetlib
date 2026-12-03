use crate::latest::{LatestRegistry, LatestSendOutcome, LatestSlot};
use crate::state::{ByteBudget, Outbound, SessionTarget};
use bytes::Bytes;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Barrier};

#[test]
fn replacing_pending_snapshot_releases_byte_budget_and_delivers_only_new_bytes() {
    let runtime = ByteBudget::new(64);
    let session = ByteBudget::new(64);
    let first =
        Outbound::with_budgets(Bytes::from_static(b"old-snapshot"), &runtime, &session).unwrap();
    let pickups = Arc::new(AtomicU64::new(0));
    let slot = LatestSlot::new(first, Arc::clone(&pickups));
    assert_eq!(runtime.used(), 12);
    slot.replace(Bytes::from_static(b"new")).unwrap();
    assert_eq!(runtime.used(), 3);
    assert_eq!(session.used(), 3);
    let pending = Outbound::with_latest_slot(Arc::clone(&slot));
    let delivered = pending.resolve_latest().unwrap();
    assert_eq!(delivered.bytes, Bytes::from_static(b"new"));
    assert!(slot.take().is_none());
    assert_eq!(pickups.load(std::sync::atomic::Ordering::Relaxed), 1);
    drop(delivered);
    assert_eq!(runtime.used(), 0);
    assert_eq!(session.used(), 0);
}

#[test]
fn same_key_replaces_one_pending_tcp_queue_entry_without_reordering_other_keys() {
    let registry = LatestRegistry::default();
    let runtime = ByteBudget::new(64);
    let session = ByteBudget::new(64);
    let (sender, mut receiver) = crate::outbound_queue::channel(4);
    let target = SessionTarget::Tcp(sender);
    assert_eq!(
        registry
            .enqueue(
                7,
                1,
                Bytes::from_static(b"old"),
                &target,
                &runtime,
                &session
            )
            .unwrap(),
        LatestSendOutcome::Queued
    );
    assert_eq!(
        registry
            .enqueue(
                7,
                2,
                Bytes::from_static(b"middle"),
                &target,
                &runtime,
                &session
            )
            .unwrap(),
        LatestSendOutcome::Queued
    );
    assert_eq!(
        registry
            .enqueue(
                7,
                1,
                Bytes::from_static(b"new"),
                &target,
                &runtime,
                &session
            )
            .unwrap(),
        LatestSendOutcome::Replaced
    );
    assert_eq!(runtime.used(), 9);
    assert_eq!(
        receiver.try_recv().unwrap().resolve_latest().unwrap().bytes,
        Bytes::from_static(b"new")
    );
    assert_eq!(
        receiver.try_recv().unwrap().resolve_latest().unwrap().bytes,
        Bytes::from_static(b"middle")
    );
    assert!(receiver.try_recv().is_err());
    assert_eq!(runtime.used(), 0);
}

#[test]
fn kcp_pending_slot_replaces_before_worker_take_but_not_after() {
    let registry = LatestRegistry::default();
    let runtime = ByteBudget::new(128);
    let session = ByteBudget::new(128);
    let (sender, mut receiver) = crate::outbound_queue::channel(4);
    let target = SessionTarget::Kcp {
        sender,
        peer: "127.0.0.1:9999".parse().unwrap(),
        cleanup: None,
    };
    assert_eq!(
        registry
            .enqueue(
                7,
                4,
                Bytes::from_static(b"first"),
                &target,
                &runtime,
                &session
            )
            .unwrap(),
        LatestSendOutcome::Queued
    );
    assert_eq!(
        registry
            .enqueue(
                7,
                4,
                Bytes::from_static(b"second"),
                &target,
                &runtime,
                &session
            )
            .unwrap(),
        LatestSendOutcome::Replaced
    );
    let first = receiver.try_recv().unwrap().1.resolve_latest().unwrap();
    assert_eq!(first.bytes, Bytes::from_static(b"second"));
    assert_eq!(
        registry
            .enqueue(
                7,
                4,
                Bytes::from_static(b"third"),
                &target,
                &runtime,
                &session
            )
            .unwrap(),
        LatestSendOutcome::Queued
    );
    let third = receiver.try_recv().unwrap().1.resolve_latest().unwrap();
    assert_eq!(third.bytes, Bytes::from_static(b"third"));
    drop((first, third));
    assert_eq!(runtime.used(), 0);
}

#[test]
fn failed_growth_keeps_old_snapshot_and_closing_releases_reservation() {
    let registry = LatestRegistry::default();
    let runtime = ByteBudget::new(8);
    let session = ByteBudget::new(8);
    let (sender, receiver) = crate::outbound_queue::channel(2);
    let target = SessionTarget::Tcp(sender);
    registry
        .enqueue(
            8,
            1,
            Bytes::from_static(b"old"),
            &target,
            &runtime,
            &session,
        )
        .unwrap();
    assert_eq!(
        registry
            .enqueue(
                8,
                1,
                Bytes::from_static(b"too-long-new"),
                &target,
                &runtime,
                &session
            )
            .unwrap_err()
            .code(),
        rnet_core::ErrorCode::WouldBlock
    );
    assert_eq!(runtime.used(), 3);
    registry.forget_session(8);
    drop(receiver);
    assert_eq!(runtime.used(), 0);
}

#[test]
fn concurrent_same_key_admission_keeps_one_bounded_pending_frame() {
    let registry = Arc::new(LatestRegistry::default());
    let runtime = ByteBudget::new(16);
    let session = ByteBudget::new(16);
    let (sender, mut receiver) = crate::outbound_queue::channel(1);
    let target = Arc::new(SessionTarget::Tcp(sender));
    let barrier = Arc::new(Barrier::new(8));
    let workers: Vec<_> = (0..8u8)
        .map(|byte| {
            let registry = Arc::clone(&registry);
            let runtime = Arc::clone(&runtime);
            let session = Arc::clone(&session);
            let target = Arc::clone(&target);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                registry.enqueue(
                    42,
                    1,
                    Bytes::from(vec![byte; 4]),
                    &target,
                    &runtime,
                    &session,
                )
            })
        })
        .collect();
    let outcomes: Vec<_> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap().unwrap())
        .collect();
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| **outcome == LatestSendOutcome::Queued)
            .count(),
        1
    );
    assert_eq!(registry.replacements(), 7);
    assert_eq!(runtime.used(), 4);
    assert_eq!(session.used(), 4);
    let delivered = receiver.try_recv().unwrap().resolve_latest().unwrap();
    assert_eq!(delivered.bytes.len(), 4);
    assert!(delivered
        .bytes
        .iter()
        .all(|byte| *byte == delivered.bytes[0]));
    assert!(receiver.try_recv().is_err());
    drop(delivered);
    assert_eq!(runtime.used(), 0);
    assert_eq!(session.used(), 0);
    let snapshot = registry.snapshot();
    assert_eq!(snapshot.pending_replaced, 7);
    assert_eq!(snapshot.worker_pickups, 1);
}

#[test]
fn latest_admission_failures_are_split_by_stable_reason() {
    let registry = LatestRegistry::default();
    for code in [
        rnet_core::ErrorCode::WouldBlock,
        rnet_core::ErrorCode::InvalidHandle,
        rnet_core::ErrorCode::InvalidState,
        rnet_core::ErrorCode::HandshakeRequired,
        rnet_core::ErrorCode::NotSupported,
        rnet_core::ErrorCode::MessageTooLarge,
        rnet_core::ErrorCode::IoError,
    ] {
        registry.record_admission_failure(code);
    }
    let snapshot = registry.snapshot();
    assert_eq!(snapshot.admission_would_block, 1);
    assert_eq!(snapshot.admission_invalid_handle, 1);
    assert_eq!(snapshot.admission_invalid_state, 1);
    assert_eq!(snapshot.admission_handshake_required, 1);
    assert_eq!(snapshot.admission_not_supported, 1);
    assert_eq!(snapshot.admission_message_too_large, 1);
    assert_eq!(snapshot.admission_other_failures, 1);
}

#[test]
fn public_latest_send_records_rejected_admission() {
    let runtime = crate::NetworkRuntime::new(crate::RuntimeConfig::default()).unwrap();
    assert_eq!(
        runtime
            .send_payload_latest(0xdead_beef, 1, b"snapshot")
            .unwrap_err()
            .code(),
        rnet_core::ErrorCode::InvalidHandle
    );
    assert_eq!(
        runtime.latest_transport_snapshot().admission_invalid_handle,
        1
    );
    runtime.stop(std::time::Duration::ZERO).unwrap();
}
