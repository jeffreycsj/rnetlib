use bytes::BytesMut;
use rnet_transport::{KcpEngine, RustKcpEngine};

#[test]
fn kcp_recovers_a_message_after_loss_and_reordering() {
    let mut sender = RustKcpEngine::new(77).expect("sender");
    let mut receiver = RustKcpEngine::new(77).expect("receiver");
    let payload = vec![42_u8; 4096];
    sender.send(&payload).expect("queue payload");

    let mut dropped_one = false;
    let mut received = BytesMut::new();
    for now in (0..10_000).step_by(10) {
        let mut sender_packets = Vec::new();
        sender.update(now, &mut |packet| sender_packets.push(packet.to_vec()));
        sender_packets.reverse();
        for packet in sender_packets {
            if !dropped_one {
                dropped_one = true;
                continue;
            }
            receiver.input(&packet, now).expect("receiver input");
        }

        let mut receiver_packets = Vec::new();
        receiver.update(now, &mut |packet| receiver_packets.push(packet.to_vec()));
        for packet in receiver_packets {
            sender.input(&packet, now).expect("sender input");
        }
        if receiver.recv(&mut received).expect("receive") == Some(payload.len()) {
            assert_eq!(received.as_ref(), payload.as_slice());
            assert!(sender.observed_rtt().is_some());
            return;
        }
    }
    panic!("KCP did not recover the payload");
}

#[test]
fn kcp_packets_honor_the_runtime_mtu() {
    let mut sender = RustKcpEngine::new_with_mtu(88, 576).expect("sender");
    sender.send(&vec![7_u8; 4096]).expect("queue payload");

    let mut packets = Vec::new();
    sender.update(0, &mut |packet| packets.push(packet.to_vec()));

    assert!(!packets.is_empty());
    assert!(packets.iter().all(|packet| packet.len() <= 576));
}

#[test]
fn kcp_rejects_payloads_beyond_the_unacknowledged_byte_budget() {
    let mut sender = RustKcpEngine::new_with_limits(99, 576, 1000).expect("sender");
    sender.send(&vec![1_u8; 400]).expect("first payload");

    let error = sender
        .send(&vec![2_u8; 400])
        .expect_err("second payload must exceed the KCP budget");

    assert_eq!(error.code(), rnet_core::ErrorCode::WouldBlock);
}

#[test]
fn malformed_kcp_headers_cannot_panic_the_process() {
    // These packets are minimized regression inputs from the KCP fuzz target. They exercise ACK
    // time arithmetic, fragment arithmetic, sequence comparison, and peer-window validation.
    let packets: &[&[u8]] = &[
        &[
            0x01, 0x00, 0x00, 0x00, 0x52, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x80, 0x1c, 0x00,
            0x1c, 0x00, 0x03, 0xf3, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1c, 0x01, 0x00, 0x00,
            0x00,
        ],
        &[
            0x01, 0x00, 0x00, 0x00, 0x51, 0x00, 0x02, 0xfc, 0x00, 0x1a, 0x32, 0xff, 0x00, 0x00,
            0x00, 0x80, 0xfa, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ],
        &[
            0x01, 0x00, 0x00, 0x00, 0x52, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80, 0x09, 0x00,
            0xff, 0xff, 0x00, 0x00, 0xfa, 0x04, 0x00, 0x00, 0x00, 0x00,
        ],
    ];

    for packet in packets {
        let mut engine = RustKcpEngine::new_with_mtu(1, 586).expect("engine");
        let result =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| engine.input(packet, 255)));

        assert!(result.is_ok(), "malformed network input must not unwind");
        assert_eq!(
            result.unwrap().unwrap_err().code(),
            rnet_core::ErrorCode::ProtocolError
        );
    }
}

#[test]
fn kcp_accepts_valid_serials_across_the_signed_boundary() {
    let mut packet = Vec::with_capacity(24);
    packet.extend_from_slice(&1_u32.to_le_bytes());
    packet.push(82); // ACK
    packet.push(0);
    packet.extend_from_slice(&128_u16.to_le_bytes());
    packet.extend_from_slice(&0x7fff_fff0_u32.to_le_bytes());
    packet.extend_from_slice(&0x8000_0000_u32.to_le_bytes());
    packet.extend_from_slice(&0x8000_0000_u32.to_le_bytes());
    packet.extend_from_slice(&0_u32.to_le_bytes());
    let mut engine = RustKcpEngine::new(1).expect("engine");

    engine
        .input(&packet, 0x8000_0010)
        .expect("the full KCP serial number space must remain usable");
}

#[test]
fn delayed_ack_over_a_minute_and_across_clock_wrap_is_accepted() {
    for start in [0, u32::MAX as u64 - 10_000] {
        let mut sender = RustKcpEngine::new(91).unwrap();
        let mut receiver = RustKcpEngine::new(91).unwrap();
        sender.send(b"delayed").unwrap();
        let mut packets = Vec::new();
        sender.update(start, &mut |packet| packets.push(packet.to_vec()));
        assert!(!packets.is_empty());
        for packet in packets {
            receiver.input(&packet, start).unwrap();
        }
        let mut acknowledgements = Vec::new();
        receiver.update(start, &mut |packet| acknowledgements.push(packet.to_vec()));
        assert!(!acknowledgements.is_empty());
        for packet in acknowledgements {
            sender
                .input(&packet, start + 90_000)
                .expect("valid delayed ACK");
        }
    }
}

#[test]
fn exhausted_kcp_retransmissions_reject_further_sends() {
    let mut sender = RustKcpEngine::new(92).unwrap();
    sender.send(b"unreachable").unwrap();
    for now in (0..10_000_000).step_by(60_000) {
        sender.update(now, &mut |_| {});
    }
    assert!(
        sender.send(b"must not queue forever").is_err(),
        "dead KCP link still admits work"
    );
}

#[test]
fn new_data_and_ack_flush_before_the_periodic_interval() {
    let mut sender = RustKcpEngine::new(88).unwrap();
    let mut receiver = RustKcpEngine::new(88).unwrap();
    sender.update(0, &mut |_| {});
    receiver.update(0, &mut |_| {});
    sender.send(b"tick").unwrap();
    let mut packets = Vec::new();
    sender.update(1, &mut |p| packets.push(p.to_vec()));
    assert_eq!(
        packets.len(),
        1,
        "fresh data waited for the 10ms periodic interval"
    );
    receiver.input(&packets[0], 2).unwrap();
    let mut received = BytesMut::new();
    assert_eq!(receiver.recv(&mut received).unwrap(), Some(4));
    let mut acks = Vec::new();
    receiver.update(2, &mut |p| acks.push(p.to_vec()));
    assert!(!acks.is_empty(), "ACK waited for the periodic interval");
    for ack in acks {
        sender.input(&ack, 3).unwrap();
    }
    packets.clear();
    for now in [3, 10, 1000] {
        sender.update(now, &mut |p| packets.push(p.to_vec()));
    }
    assert!(packets.is_empty(), "acknowledged message retransmitted");
}
