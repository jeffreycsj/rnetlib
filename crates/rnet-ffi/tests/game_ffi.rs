use rnet::{
    rnet_game_auth_decide, rnet_game_buffer_release, rnet_game_client_connect,
    rnet_game_client_resume_connect, rnet_game_clock_micros, rnet_game_clock_sync_snapshot,
    rnet_game_config_init, rnet_game_endpoint_local_port, rnet_game_flush_realtime,
    rnet_game_issue_resume_ticket, rnet_game_metrics_snapshot, rnet_game_network_quality,
    rnet_game_poll_events, rnet_game_profile_defaults, rnet_game_prometheus_snapshot,
    rnet_game_range_buffer_snapshot, rnet_game_realtime_queue_snapshot, rnet_game_runtime_create,
    rnet_game_runtime_destroy, rnet_game_runtime_stop, rnet_game_scheduled_queue_snapshot,
    rnet_game_send, rnet_game_send_ex, rnet_game_send_latest, rnet_game_send_latest_with_tick,
    rnet_game_server_listen, rnet_game_session_close, rnet_runtime_create, rnet_runtime_destroy,
    rnet_runtime_stop, RnetClientSecurity, RnetConfig, RnetGameBuffer, RnetGameClientConfig,
    RnetGameClockSync, RnetGameConfig, RnetGameEvent, RnetGameMetrics, RnetGameQuality,
    RnetGameRangeBuffer, RnetGameRealtimeQueue, RnetGameScheduledQueue, RnetGameSendOptions,
    RnetGameServerConfig, RnetLogger, RnetSlice, RNET_ABI_VERSION, RNET_E_HANDSHAKE_REQUIRED,
    RNET_E_INVALID_ARGUMENT, RNET_E_INVALID_HANDLE, RNET_E_INVALID_STATE, RNET_E_WOULD_BLOCK,
    RNET_GAME_AUTH_REQUEST, RNET_GAME_MESSAGE, RNET_GAME_PRIORITY_HIGH, RNET_GAME_PROFILE_REALTIME,
    RNET_GAME_PROFILE_RELIABLE_REALTIME, RNET_GAME_PROFILE_SESSION, RNET_GAME_RESUME_REQUEST,
    RNET_GAME_RESUME_TICKET, RNET_GAME_SESSION_READY, RNET_GAME_SESSION_RESUMED, RNET_LOG_INFO,
    RNET_OK, RNET_TRANSPORT_KCP, RNET_TRANSPORT_TCP, RNET_TRANSPORT_UDP,
};
use rnet_security::Keypair;
use std::mem::size_of;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

static GAME_LOG_REPORTED_RUNTIME: AtomicU64 = AtomicU64::new(0);
static GAME_LOG_CALLBACK_STOP: AtomicI32 = AtomicI32::new(i32::MAX);
static GAME_LOG_CALLBACK_DESTROY: AtomicI32 = AtomicI32::new(i32::MAX);
static GAME_LOG_CALLBACK_METRICS: AtomicI32 = AtomicI32::new(i32::MAX);
static GAME_LOG_RECORDS: AtomicU64 = AtomicU64::new(0);

#[test]
fn game_profiles_return_stable_transport_and_encryption_defaults() {
    for (profile, expected_transport) in [
        (RNET_GAME_PROFILE_REALTIME, RNET_TRANSPORT_UDP),
        (RNET_GAME_PROFILE_RELIABLE_REALTIME, RNET_TRANSPORT_KCP),
        (RNET_GAME_PROFILE_SESSION, RNET_TRANSPORT_TCP),
    ] {
        let mut transport = u32::MAX;
        let mut encrypted = 0;
        assert_eq!(
            unsafe { rnet_game_profile_defaults(profile, &mut transport, &mut encrypted) },
            RNET_OK
        );
        assert_eq!(transport, expected_transport);
        assert_eq!(encrypted, 1);
    }
    let mut transport = 0;
    let mut encrypted = 0;
    assert_eq!(
        unsafe { rnet_game_profile_defaults(0, &mut transport, &mut encrypted) },
        RNET_E_INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe {
            rnet_game_profile_defaults(
                RNET_GAME_PROFILE_SESSION,
                std::ptr::null_mut(),
                &mut encrypted,
            )
        },
        RNET_E_INVALID_ARGUMENT
    );
}

#[test]
fn game_config_applies_bounded_scheduler_limits() {
    let mut config = RnetGameConfig::default();
    assert_eq!(unsafe { rnet_game_config_init(&mut config) }, RNET_OK);
    config.scheduled_max_queued_bytes = 1024;
    config.scheduled_max_session_queued_bytes = 2048;
    let mut runtime = 0;
    assert_eq!(
        unsafe { rnet_game_runtime_create(&config, std::ptr::null(), &mut runtime) },
        RNET_E_INVALID_ARGUMENT
    );
    assert_eq!(runtime, 0);

    config.scheduled_max_session_queued_bytes = 512;
    config.scheduled_max_queued_messages = 8;
    config.scheduled_flush_batch = 2;
    assert_eq!(
        unsafe { rnet_game_runtime_create(&config, std::ptr::null(), &mut runtime) },
        RNET_OK
    );
    assert_ne!(runtime, 0);
    assert_eq!(rnet_game_runtime_stop(runtime, 0), RNET_OK);
    assert_eq!(rnet_game_runtime_destroy(runtime), RNET_OK);

    let mut legacy = RnetGameConfig::default();
    assert_eq!(unsafe { rnet_game_config_init(&mut legacy) }, RNET_OK);
    assert_eq!(legacy.struct_size as usize, size_of::<RnetGameConfig>());
}

#[test]
fn range_game_c_abi_selects_highest_common_business_version() {
    use rnet::{
        rnet_game_client_connect, rnet_game_selected_protocol_version, rnet_game_server_listen,
        rnet_game_transport_latest_replacements, rnet_game_transport_latest_snapshot,
        RnetGameClientConfig, RnetGameServerConfig, RnetGameTransportLatest,
    };
    let server_key = Keypair::generate().unwrap();
    let client_key = Keypair::generate().unwrap();
    let security =
        RnetClientSecurity::pinned(slice(&client_key.private), slice(&server_key.public));
    let mut runtime = 0;
    assert_eq!(
        unsafe { rnet_game_runtime_create(&RnetGameConfig::default(), &security, &mut runtime) },
        RNET_OK
    );
    let server = RnetGameServerConfig {
        struct_size: size_of::<RnetGameServerConfig>() as u32,
        abi_version: RNET_ABI_VERSION,
        transport: RNET_TRANSPORT_TCP,
        initial_encryption: 1,
        bind_host: slice(b"127.0.0.1"),
        bind_port: 0,
        reserved: 0,
        local_private_key: slice(&server_key.private),
        protocol_id: 77,
        min_version: 2,
        max_version: 9,
    };
    let mut listener = 0;
    assert_eq!(
        unsafe { rnet_game_server_listen(runtime, &server, &mut listener) },
        RNET_OK
    );
    let mut port = 0;
    assert_eq!(
        unsafe { rnet_game_endpoint_local_port(runtime, listener, &mut port) },
        RNET_OK
    );
    let client = RnetGameClientConfig {
        bind_host: slice(b"127.0.0.1"),
        bind_port: 0,
        reserved4: 0,
        struct_size: size_of::<RnetGameClientConfig>() as u32,
        abi_version: RNET_ABI_VERSION,
        transport: RNET_TRANSPORT_TCP,
        reserved: 0,
        remote_host: slice(b"localhost"),
        remote_port: port,
        reserved2: 0,
        join_ticket: slice(b"join"),
        protocol_id: 77,
        min_version: 4,
        max_version: 7,
        reserved3: 0,
        build_id: 0,
        capabilities: 0,
    };
    let mut client_endpoint = 0;
    assert_eq!(
        unsafe { rnet_game_client_connect(runtime, &client, &mut client_endpoint) },
        RNET_OK
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut ready = 0;
    while ready < 2 && Instant::now() < deadline {
        let mut events = [RnetGameEvent::default(); 16];
        let mut count = 0;
        assert_eq!(
            unsafe {
                rnet_game_poll_events(runtime, events.as_mut_ptr(), events.len(), 10, &mut count)
            },
            RNET_OK
        );
        for event in events.iter().take(count) {
            if event.event_type == RNET_GAME_AUTH_REQUEST {
                let mut selected = 0;
                assert_eq!(
                    unsafe {
                        rnet_game_selected_protocol_version(runtime, event.session, &mut selected)
                    },
                    RNET_OK
                );
                assert_eq!(selected, 7);
                assert_eq!(rnet_game_auth_decide(runtime, event.session, 1), RNET_OK);
            } else if event.event_type == RNET_GAME_SESSION_READY {
                ready += 1;
            }
            if event.buffer_token != 0 {
                assert_eq!(
                    rnet_game_buffer_release(runtime, event.buffer_token),
                    RNET_OK
                );
            }
        }
    }
    assert_eq!(ready, 2);
    let mut replaced = u64::MAX;
    assert_eq!(
        unsafe { rnet_game_transport_latest_replacements(runtime, &mut replaced) },
        RNET_OK
    );
    assert_eq!(replaced, 0);
    let mut latest = RnetGameTransportLatest::default();
    assert_eq!(
        unsafe { rnet_game_transport_latest_snapshot(runtime, &mut latest) },
        RNET_OK
    );
    assert_eq!(latest.pending_replaced, 0);
    assert_eq!(latest.worker_pickups, 0);
    assert_eq!(
        latest.struct_size as usize,
        size_of::<RnetGameTransportLatest>()
    );
    assert_eq!(rnet_game_runtime_stop(runtime, 0), RNET_OK);
    assert_eq!(rnet_game_runtime_destroy(runtime), RNET_OK);
}

unsafe extern "C" fn game_log_callback(
    _user_data: *mut std::ffi::c_void,
    _timestamp: u64,
    _level: u32,
    event_name: *const u8,
    event_name_len: usize,
    runtime: u64,
    _endpoint: u64,
    _session: u64,
    _transport: u32,
    _error_code: i32,
    _correlation_id: u64,
    _message: *const u8,
    _message_len: usize,
) {
    let name = unsafe { std::slice::from_raw_parts(event_name, event_name_len) };
    if name == b"game_runtime_started" {
        GAME_LOG_REPORTED_RUNTIME.store(runtime, Ordering::Release);
        let mut metrics = RnetGameMetrics::default();
        GAME_LOG_CALLBACK_METRICS.store(
            unsafe { rnet_game_metrics_snapshot(runtime, &mut metrics) },
            Ordering::Release,
        );
        GAME_LOG_CALLBACK_STOP.store(rnet_game_runtime_stop(runtime, 0), Ordering::Release);
        GAME_LOG_CALLBACK_DESTROY.store(rnet_game_runtime_destroy(runtime), Ordering::Release);
        GAME_LOG_RECORDS.fetch_add(1, Ordering::Relaxed);
    }
}

fn slice(bytes: &[u8]) -> RnetSlice {
    RnetSlice {
        ptr: bytes.as_ptr(),
        len: bytes.len(),
    }
}

#[test]
fn game_metrics_distinguish_unconfigured_logger_and_reject_null_output() {
    let mut runtime = 0;
    assert_eq!(
        unsafe {
            rnet_game_runtime_create(&RnetGameConfig::default(), std::ptr::null(), &mut runtime)
        },
        RNET_OK
    );
    let mut metrics = RnetGameMetrics::default();
    assert_eq!(
        unsafe { rnet_game_metrics_snapshot(runtime, &mut metrics) },
        RNET_OK
    );
    assert_eq!(metrics.struct_size as usize, size_of::<RnetGameMetrics>());
    assert_eq!(metrics.abi_version, RNET_ABI_VERSION);
    assert_eq!(metrics.logger_available, 0);
    assert_eq!(metrics.heartbeat_rtt_samples, 0);
    assert_eq!(metrics.clock_samples, 0);
    assert_eq!(
        unsafe { rnet_game_metrics_snapshot(runtime, std::ptr::null_mut()) },
        RNET_E_INVALID_ARGUMENT
    );
    assert_eq!(rnet_game_runtime_stop(runtime, 0), RNET_OK);
    assert_eq!(rnet_game_runtime_destroy(runtime), RNET_OK);
}

#[test]
fn game_logger_callback_can_query_metrics_but_cannot_stop_or_destroy_runtime() {
    GAME_LOG_REPORTED_RUNTIME.store(0, Ordering::Release);
    GAME_LOG_CALLBACK_STOP.store(i32::MAX, Ordering::Release);
    GAME_LOG_CALLBACK_DESTROY.store(i32::MAX, Ordering::Release);
    GAME_LOG_CALLBACK_METRICS.store(i32::MAX, Ordering::Release);
    GAME_LOG_RECORDS.store(0, Ordering::Release);
    let logger = RnetLogger {
        struct_size: size_of::<RnetLogger>() as u32,
        abi_version: RNET_ABI_VERSION,
        log: Some(game_log_callback),
        user_data: std::ptr::null_mut(),
        min_level: RNET_LOG_INFO,
    };
    let mut runtime = 0;
    assert_eq!(
        unsafe {
            rnet_game_runtime_create(
                &RnetGameConfig {
                    logger: &logger,
                    ..RnetGameConfig::default()
                },
                std::ptr::null(),
                &mut runtime,
            )
        },
        RNET_OK
    );
    let mut metrics = RnetGameMetrics::default();
    assert_eq!(
        unsafe { rnet_game_metrics_snapshot(runtime, &mut metrics) },
        RNET_OK
    );
    assert_eq!(metrics.logger_available, 1);
    let deadline = Instant::now() + Duration::from_secs(1);
    while GAME_LOG_RECORDS.load(Ordering::Acquire) == 0 && Instant::now() < deadline {
        let mut events = [RnetGameEvent::default(); 4];
        let mut count = 0;
        assert_eq!(
            unsafe {
                rnet_game_poll_events(runtime, events.as_mut_ptr(), events.len(), 5, &mut count)
            },
            RNET_OK
        );
    }
    assert_eq!(GAME_LOG_RECORDS.load(Ordering::Acquire), 1);
    assert_eq!(GAME_LOG_REPORTED_RUNTIME.load(Ordering::Acquire), runtime);
    assert_eq!(GAME_LOG_CALLBACK_METRICS.load(Ordering::Acquire), RNET_OK);
    assert_eq!(
        GAME_LOG_CALLBACK_STOP.load(Ordering::Acquire),
        RNET_E_INVALID_STATE
    );
    assert_eq!(
        GAME_LOG_CALLBACK_DESTROY.load(Ordering::Acquire),
        RNET_E_INVALID_STATE
    );
    let deadline = Instant::now() + Duration::from_secs(1);
    while metrics.logger_callback_samples == 0 && Instant::now() < deadline {
        assert_eq!(
            unsafe { rnet_game_metrics_snapshot(runtime, &mut metrics) },
            RNET_OK
        );
        std::thread::yield_now();
    }
    assert!(metrics.logger_callback_samples >= 1);
    assert_eq!(rnet_game_runtime_stop(runtime, 0), RNET_OK);
    assert_eq!(rnet_game_runtime_destroy(runtime), RNET_OK);
}

#[test]
fn game_create_accepts_absent_logger_and_rejects_malformed_logger() {
    let mut runtime = 0;
    assert_eq!(
        unsafe {
            rnet_game_runtime_create(&RnetGameConfig::default(), std::ptr::null(), &mut runtime)
        },
        RNET_OK
    );
    assert_eq!(rnet_game_runtime_stop(runtime, 0), RNET_OK);
    assert_eq!(rnet_game_runtime_destroy(runtime), RNET_OK);
    runtime = 0;
    let logger = RnetLogger {
        struct_size: size_of::<RnetLogger>() as u32,
        abi_version: RNET_ABI_VERSION,
        log: None,
        user_data: std::ptr::null_mut(),
        min_level: RNET_LOG_INFO,
    };
    assert_eq!(
        unsafe {
            rnet_game_runtime_create(
                &RnetGameConfig {
                    logger: &logger,
                    ..RnetGameConfig::default()
                },
                std::ptr::null(),
                &mut runtime,
            )
        },
        RNET_E_INVALID_ARGUMENT
    );
    assert_eq!(runtime, 0);
}

#[test]
fn game_and_transport_runtime_handles_are_not_interchangeable() {
    let mut game = 0;
    assert_eq!(
        unsafe {
            rnet_game_runtime_create(&RnetGameConfig::default(), std::ptr::null(), &mut game)
        },
        RNET_OK
    );
    let mut transport = 0;
    assert_eq!(
        unsafe { rnet_runtime_create(&RnetConfig::default(), std::ptr::null(), &mut transport) },
        RNET_OK
    );
    assert_eq!(rnet_game_runtime_stop(transport, 0), RNET_E_INVALID_HANDLE);
    assert_eq!(rnet_runtime_stop(game, 0), RNET_E_INVALID_HANDLE);
    assert_eq!(rnet_game_runtime_stop(game, 0), RNET_OK);
    assert_eq!(rnet_game_runtime_destroy(game), RNET_OK);
    assert_eq!(rnet_game_runtime_stop(game, 0), RNET_E_INVALID_HANDLE);
    assert_eq!(rnet_runtime_stop(transport, 0), RNET_OK);
    assert_eq!(rnet_runtime_destroy(transport), RNET_OK);
}

#[test]
fn game_runtime_accepts_production_network_capacity_tuning() {
    let network = RnetConfig {
        max_endpoints: 1,
        ..RnetConfig::default()
    };
    let mut rejected = network;
    rejected.abi_version = 2;
    let rejected_config = RnetGameConfig {
        network_config: &rejected,
        ..RnetGameConfig::default()
    };
    let mut runtime = 0;
    assert_eq!(
        unsafe { rnet_game_runtime_create(&rejected_config, std::ptr::null(), &mut runtime) },
        RNET_E_INVALID_ARGUMENT
    );
    let config = RnetGameConfig {
        network_config: &network,
        ..RnetGameConfig::default()
    };
    assert_eq!(
        unsafe { rnet_game_runtime_create(&config, std::ptr::null(), &mut runtime) },
        RNET_OK
    );
    let key = Keypair::generate().unwrap();
    let server = RnetGameServerConfig {
        struct_size: size_of::<RnetGameServerConfig>() as u32,
        abi_version: RNET_ABI_VERSION,
        transport: RNET_TRANSPORT_TCP,
        initial_encryption: 1,
        bind_host: slice(b"127.0.0.1"),
        bind_port: 0,
        reserved: 0,
        local_private_key: slice(&key.private),
        protocol_id: 5,
        min_version: 1,
        max_version: 1,
    };
    let mut first = 0;
    assert_eq!(
        unsafe { rnet_game_server_listen(runtime, &server, &mut first) },
        RNET_OK
    );
    let mut second = 0;
    assert_eq!(
        unsafe { rnet_game_server_listen(runtime, &server, &mut second) },
        RNET_E_WOULD_BLOCK
    );
    assert_eq!(rnet_game_runtime_stop(runtime, 0), RNET_OK);
    assert_eq!(rnet_game_runtime_destroy(runtime), RNET_OK);
}

#[test]
fn game_c_api_waits_for_authorization_and_sends_opaque_payload() {
    let server_key = Keypair::generate().unwrap();
    let client_key = Keypair::generate().unwrap();
    let client_security =
        RnetClientSecurity::pinned(slice(&client_key.private), slice(&server_key.public));
    let mut config = RnetGameConfig::default();
    assert_eq!(unsafe { rnet_game_config_init(&mut config) }, RNET_OK);
    assert_eq!(config.abi_version, RNET_ABI_VERSION);
    assert_eq!(config.allow_plaintext_business_data, 0);
    config.heartbeat_interval_ms = 20;
    config.heartbeat_timeout_ms = 1_000;
    let mut runtime = 0;
    assert_eq!(
        unsafe { rnet_game_runtime_create(&config, &client_security, &mut runtime) },
        RNET_OK
    );
    let mut zero_count = usize::MAX;
    let zero_started = Instant::now();
    assert_eq!(
        unsafe { rnet_game_poll_events(runtime, std::ptr::null_mut(), 0, 1_000, &mut zero_count,) },
        RNET_OK
    );
    assert_eq!(zero_count, 0);
    assert!(
        zero_started.elapsed() < Duration::from_millis(100),
        "zero-capacity maintenance poll must not honor the blocking timeout"
    );
    let server = RnetGameServerConfig {
        struct_size: size_of::<RnetGameServerConfig>() as u32,
        abi_version: RNET_ABI_VERSION,
        transport: RNET_TRANSPORT_TCP,
        initial_encryption: 1,
        bind_host: slice(b"127.0.0.1"),
        bind_port: 0,
        reserved: 0,
        local_private_key: slice(&server_key.private),
        protocol_id: 31,
        min_version: 1,
        max_version: 1,
    };
    let mut listener = 0;
    assert_eq!(
        unsafe { rnet_game_server_listen(runtime, &server, &mut listener) },
        RNET_OK
    );
    let mut port = 0;
    assert_eq!(
        unsafe { rnet_game_endpoint_local_port(runtime, listener, &mut port) },
        RNET_OK
    );
    let client = RnetGameClientConfig {
        bind_host: slice(b"127.0.0.1"),
        bind_port: 0,
        reserved4: 0,
        struct_size: size_of::<RnetGameClientConfig>() as u32,
        abi_version: RNET_ABI_VERSION,
        transport: RNET_TRANSPORT_TCP,
        reserved: 0,
        remote_host: slice(b"localhost"),
        remote_port: port,
        reserved2: 0,
        join_ticket: slice(b"login-proof"),
        protocol_id: 31,
        min_version: 1,
        max_version: 1,
        reserved3: 0,
        build_id: 0,
        capabilities: 0,
    };
    let mut client_endpoint = 0;
    assert_eq!(
        unsafe { rnet_game_client_connect(runtime, &client, &mut client_endpoint) },
        RNET_OK
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut server_session = None;
    let mut client_session = None;
    let mut received = false;
    let mut message_token = 0;
    while Instant::now() < deadline && !received {
        let mut events = [RnetGameEvent::default(); 16];
        let mut count = 0;
        assert_eq!(
            unsafe {
                rnet_game_poll_events(runtime, events.as_mut_ptr(), events.len(), 10, &mut count)
            },
            RNET_OK
        );
        for event in events.iter().take(count) {
            match event.event_type {
                RNET_GAME_AUTH_REQUEST => {
                    assert_eq!(event.endpoint, listener);
                    assert_eq!(
                        unsafe { std::slice::from_raw_parts(event.data, event.data_len) },
                        b"login-proof"
                    );
                    assert_eq!(
                        unsafe { rnet_game_send(runtime, event.session, slice(b"too-early")) },
                        RNET_E_HANDSHAKE_REQUIRED
                    );
                    assert_eq!(rnet_game_auth_decide(runtime, event.session, 1), RNET_OK);
                }
                RNET_GAME_SESSION_READY if event.endpoint == listener => {
                    server_session = Some(event.session);
                }
                RNET_GAME_SESSION_READY if event.endpoint == client_endpoint => {
                    client_session = Some(event.session);
                    assert_eq!(
                        unsafe { rnet_game_send(runtime, event.session, slice(b"opaque-payload")) },
                        RNET_OK
                    );
                }
                RNET_GAME_MESSAGE => {
                    assert_eq!(Some(event.session), server_session);
                    assert_eq!(
                        unsafe { std::slice::from_raw_parts(event.data, event.data_len) },
                        b"opaque-payload"
                    );
                    received = true;
                    message_token = event.buffer_token;
                }
                _ => {}
            }
            if event.buffer_token != 0 && event.buffer_token != message_token {
                assert_eq!(
                    rnet_game_buffer_release(runtime, event.buffer_token),
                    RNET_OK
                );
            }
        }
    }
    assert!(client_session.is_some());
    assert!(received);
    let mut scheduled = RnetGameScheduledQueue::default();
    assert_eq!(
        unsafe { rnet_game_scheduled_queue_snapshot(runtime, &mut scheduled) },
        RNET_OK
    );
    let forwarded_before = scheduled.forwarded;
    let advanced = RnetGameSendOptions {
        has_sequence: 1,
        sequence: 77,
        has_tick: 1,
        tick: 88,
        correlation_id: 0xCAFE_BABE,
        priority: RNET_GAME_PRIORITY_HIGH,
        ..RnetGameSendOptions::default()
    };
    assert_eq!(
        unsafe {
            rnet_game_send_ex(
                runtime,
                client_session.expect("client session"),
                slice(b"advanced"),
                &advanced,
            )
        },
        RNET_OK
    );
    assert_eq!(
        unsafe { rnet_game_scheduled_queue_snapshot(runtime, &mut scheduled) },
        RNET_OK
    );
    assert_eq!(scheduled.queued_messages, 1);
    let advanced_deadline = Instant::now() + Duration::from_secs(2);
    let mut advanced_received = false;
    while Instant::now() < advanced_deadline && !advanced_received {
        let mut events = [RnetGameEvent::default(); 8];
        let mut count = 0;
        assert_eq!(
            unsafe {
                rnet_game_poll_events(runtime, events.as_mut_ptr(), events.len(), 10, &mut count)
            },
            RNET_OK
        );
        for event in events.iter().take(count) {
            if event.event_type == RNET_GAME_MESSAGE {
                assert_eq!(event.correlation_id, 0xCAFE_BABE);
                assert_eq!(event.has_sequence, 1);
                assert_eq!(event.sequence, 77);
                assert_eq!(event.has_tick, 1);
                assert_eq!(event.tick, 88);
                assert_eq!(
                    unsafe { std::slice::from_raw_parts(event.data, event.data_len) },
                    b"advanced"
                );
                advanced_received = true;
            }
            for token in [event.buffer_token, event.aux_buffer_token] {
                if token != 0 {
                    assert_eq!(rnet_game_buffer_release(runtime, token), RNET_OK);
                }
            }
        }
    }
    assert!(advanced_received);
    assert_eq!(
        unsafe { rnet_game_scheduled_queue_snapshot(runtime, &mut scheduled) },
        RNET_OK
    );
    assert_eq!(scheduled.queued_messages, 0);
    assert_eq!(scheduled.forwarded, forwarded_before + 1);
    assert!(scheduled.admitted_by_priority[2] >= 1);
    assert!(scheduled.forwarded_by_priority[2] >= 1);
    assert!(scheduled.queue_delay_samples >= 1);
    assert!(scheduled.tick_queue_delay_samples >= 1);
    let mut realtime = RnetGameRealtimeQueue::default();
    assert_eq!(
        unsafe { rnet_game_realtime_queue_snapshot(runtime, &mut realtime) },
        RNET_OK
    );
    assert_eq!(
        realtime.struct_size as usize,
        size_of::<RnetGameRealtimeQueue>()
    );
    assert_eq!(realtime.queued_messages, 0);
    assert_eq!(realtime.replaced, 0);
    let mut range = RnetGameRangeBuffer::default();
    assert_eq!(
        unsafe { rnet_game_range_buffer_snapshot(runtime, &mut range) },
        RNET_OK
    );
    assert_eq!(range.struct_size as usize, size_of::<RnetGameRangeBuffer>());
    assert!(range.max_buffered_messages > 0);
    assert!(range.max_buffered_bytes > 0);
    assert_eq!(
        unsafe { rnet_game_range_buffer_snapshot(runtime, std::ptr::null_mut()) },
        RNET_E_INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe { rnet_game_realtime_queue_snapshot(runtime, std::ptr::null_mut()) },
        RNET_E_INVALID_ARGUMENT
    );
    for tick in [None, Some(0), Some(u32::MAX)] {
        let replaced_before = realtime.replaced;
        assert_eq!(
            unsafe {
                rnet_game_send_latest_with_tick(
                    runtime,
                    client_session.unwrap(),
                    7,
                    slice(b"stale"),
                    17,
                )
            },
            RNET_OK
        );
        assert_eq!(
            unsafe {
                match tick {
                    Some(tick) => rnet_game_send_latest_with_tick(
                        runtime,
                        client_session.unwrap(),
                        7,
                        slice(b"latest"),
                        tick,
                    ),
                    None => {
                        rnet_game_send_latest(runtime, client_session.unwrap(), 7, slice(b"latest"))
                    }
                }
            },
            RNET_OK
        );
        assert_eq!(
            unsafe { rnet_game_realtime_queue_snapshot(runtime, &mut realtime) },
            RNET_OK
        );
        assert_eq!(realtime.queued_messages, 1);
        assert!(realtime.queued_bytes >= b"latest".len() as u64);
        assert_eq!(realtime.replaced, replaced_before + 1);
        // A second key tests a positive batch limit; it also covers empty snapshots without tick.
        assert_eq!(
            unsafe { rnet_game_send_latest(runtime, client_session.unwrap(), 8, slice(b"")) },
            RNET_OK
        );
        let mut forwarded = usize::MAX;
        assert_eq!(
            unsafe { rnet_game_flush_realtime(runtime, 0, &mut forwarded) },
            RNET_OK
        );
        assert_eq!(forwarded, 0);
        assert_eq!(
            unsafe { rnet_game_realtime_queue_snapshot(runtime, &mut realtime) },
            RNET_OK
        );
        assert_eq!(realtime.queued_messages, 2);
        assert_eq!(
            unsafe { rnet_game_flush_realtime(runtime, 1, &mut forwarded) },
            RNET_OK
        );
        assert_eq!(forwarded, 1);
        assert_eq!(
            unsafe { rnet_game_realtime_queue_snapshot(runtime, &mut realtime) },
            RNET_OK
        );
        assert_eq!(realtime.queued_messages, 1);
        assert_eq!(
            unsafe { rnet_game_flush_realtime(runtime, usize::MAX, &mut forwarded) },
            RNET_OK
        );
        assert_eq!(forwarded, 1);
        assert_eq!(
            unsafe { rnet_game_flush_realtime(runtime, usize::MAX, &mut forwarded) },
            RNET_OK
        );
        assert_eq!(forwarded, 0);
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut latest_received = false;
        let mut empty_received = false;
        while Instant::now() < deadline && !(latest_received && empty_received) {
            let mut events = [RnetGameEvent::default(); 16];
            let mut count = 0;
            assert_eq!(
                unsafe {
                    rnet_game_poll_events(
                        runtime,
                        events.as_mut_ptr(),
                        events.len(),
                        10,
                        &mut count,
                    )
                },
                RNET_OK
            );
            for event in events.iter().take(count) {
                if event.event_type == RNET_GAME_MESSAGE && event.session == server_session.unwrap()
                {
                    if event.data_len == 0 {
                        assert!(!empty_received);
                        assert_eq!(event.has_tick, 0);
                        empty_received = true;
                    } else {
                        assert!(!latest_received);
                        assert_eq!(
                            unsafe { std::slice::from_raw_parts(event.data, event.data_len) },
                            b"latest"
                        );
                        assert_eq!(event.has_tick, u32::from(tick.is_some()));
                        assert_eq!(event.tick, tick.unwrap_or(0));
                        latest_received = true;
                    }
                }
                if event.buffer_token != 0 {
                    assert_eq!(
                        rnet_game_buffer_release(runtime, event.buffer_token),
                        RNET_OK
                    );
                }
            }
        }
        assert!(latest_received && empty_received);
        assert_eq!(
            unsafe { rnet_game_realtime_queue_snapshot(runtime, &mut realtime) },
            RNET_OK
        );
        assert_eq!(realtime.queued_messages, 0);
        assert!(realtime.forwarded >= 1);
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut quality = RnetGameQuality::default();
    while Instant::now() < deadline && quality.available == 0 {
        assert_eq!(
            unsafe { rnet_game_network_quality(runtime, server_session.unwrap(), &mut quality) },
            RNET_OK
        );
        if quality.available == 0 {
            let mut events = [RnetGameEvent::default(); 16];
            let mut count = 0;
            assert_eq!(
                unsafe {
                    rnet_game_poll_events(
                        runtime,
                        events.as_mut_ptr(),
                        events.len(),
                        10,
                        &mut count,
                    )
                },
                RNET_OK
            );
            for event in events.iter().take(count) {
                if event.buffer_token != 0 {
                    assert_eq!(
                        rnet_game_buffer_release(runtime, event.buffer_token),
                        RNET_OK
                    );
                }
            }
        }
    }
    assert_eq!(quality.available, 1);
    assert!(quality.samples >= 1);
    assert_eq!(quality.basis, 1);
    assert_eq!(quality.has_udp_loss, 0);
    assert_eq!(quality.has_kcp_retransmissions, 0);
    let mut clock_us = 0;
    assert_eq!(
        unsafe { rnet_game_clock_micros(runtime, &mut clock_us) },
        RNET_OK
    );
    assert!(clock_us > 0);
    assert_eq!(
        unsafe { rnet_game_clock_micros(runtime, std::ptr::null_mut()) },
        RNET_E_INVALID_ARGUMENT
    );
    let mut clock = RnetGameClockSync::default();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && clock.available == 0 {
        assert_eq!(
            unsafe { rnet_game_clock_sync_snapshot(runtime, client_session.unwrap(), &mut clock) },
            RNET_OK
        );
        if clock.available == 0 {
            let mut events = [RnetGameEvent::default(); 16];
            let mut count = 0;
            assert_eq!(
                unsafe {
                    rnet_game_poll_events(
                        runtime,
                        events.as_mut_ptr(),
                        events.len(),
                        10,
                        &mut count,
                    )
                },
                RNET_OK
            );
            for event in events.iter().take(count) {
                if event.buffer_token != 0 {
                    assert_eq!(
                        rnet_game_buffer_release(runtime, event.buffer_token),
                        RNET_OK
                    );
                }
            }
        }
    }
    assert_eq!(clock.available, 1);
    assert!(clock.samples >= 1);
    assert_eq!(clock.struct_size as usize, size_of::<RnetGameClockSync>());
    let mut server_clock = RnetGameClockSync::default();
    assert_eq!(
        unsafe {
            rnet_game_clock_sync_snapshot(runtime, server_session.unwrap(), &mut server_clock)
        },
        RNET_OK
    );
    assert_eq!(server_clock.available, 0);
    assert_eq!(server_clock.samples, 0);
    let mut game_metrics = RnetGameMetrics::default();
    assert_eq!(
        unsafe { rnet_game_metrics_snapshot(runtime, &mut game_metrics) },
        RNET_OK
    );
    assert!(game_metrics.heartbeat_rtt_samples >= 1);
    assert!(game_metrics.clock_samples >= 1);
    assert_eq!(game_metrics.logger_available, 0);
    assert_eq!(
        unsafe {
            rnet_game_clock_sync_snapshot(runtime, client_session.unwrap(), std::ptr::null_mut())
        },
        RNET_E_INVALID_ARGUMENT
    );
    let mut prometheus = RnetGameBuffer::default();
    assert_eq!(
        unsafe { rnet_game_prometheus_snapshot(runtime, &mut prometheus) },
        RNET_OK
    );
    let text = unsafe { std::slice::from_raw_parts(prometheus.data, prometheus.len) };
    assert!(std::str::from_utf8(text)
        .unwrap()
        .contains("rnet_game_heartbeat_"));
    assert_eq!(rnet_game_buffer_release(runtime, prometheus.token), RNET_OK);
    assert_eq!(
        unsafe {
            rnet_game_issue_resume_ticket(runtime, server_session.unwrap(), slice(b"player-31"))
        },
        RNET_OK
    );
    assert_eq!(
        unsafe { rnet_game_metrics_snapshot(runtime, &mut game_metrics) },
        RNET_OK
    );
    assert_eq!(game_metrics.resume_tickets_issued, 1);
    assert_eq!(game_metrics.resume_outstanding_tickets, 1);
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut ticket = None;
    while Instant::now() < deadline && ticket.is_none() {
        let mut events = [RnetGameEvent::default(); 16];
        let mut count = 0;
        assert_eq!(
            unsafe {
                rnet_game_poll_events(runtime, events.as_mut_ptr(), events.len(), 10, &mut count)
            },
            RNET_OK
        );
        for event in events.iter().take(count) {
            if event.event_type == RNET_GAME_RESUME_TICKET {
                assert_eq!(event.endpoint, client_endpoint);
                ticket = Some(
                    unsafe { std::slice::from_raw_parts(event.data, event.data_len) }.to_vec(),
                );
            }
            if event.buffer_token != 0 {
                assert_eq!(
                    rnet_game_buffer_release(runtime, event.buffer_token),
                    RNET_OK
                );
            }
        }
    }
    let ticket = ticket.expect("resume ticket");
    assert_eq!(
        rnet_game_session_close(runtime, client_session.unwrap()),
        RNET_OK
    );
    let mut resumed_endpoint = 0;
    assert_eq!(
        unsafe {
            rnet_game_client_resume_connect(
                runtime,
                &client,
                client_session.unwrap(),
                slice(&ticket),
                &mut resumed_endpoint,
            )
        },
        RNET_OK
    );
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut server_mapping = false;
    let mut client_mapping = false;
    while Instant::now() < deadline && (!server_mapping || !client_mapping) {
        let mut events = [RnetGameEvent::default(); 16];
        let mut count = 0;
        assert_eq!(
            unsafe {
                rnet_game_poll_events(runtime, events.as_mut_ptr(), events.len(), 10, &mut count)
            },
            RNET_OK
        );
        for event in events.iter().take(count) {
            if event.event_type == RNET_GAME_RESUME_REQUEST {
                assert_eq!(event.related_session, server_session.unwrap());
                assert_eq!(
                    unsafe { std::slice::from_raw_parts(event.data, event.data_len) },
                    b"player-31"
                );
                assert_eq!(
                    unsafe { std::slice::from_raw_parts(event.aux_data, event.aux_data_len) },
                    b"login-proof"
                );
                assert_eq!(rnet_game_auth_decide(runtime, event.session, 1), RNET_OK);
            } else if event.event_type == RNET_GAME_SESSION_RESUMED {
                if event.endpoint == listener {
                    assert_eq!(event.related_session, server_session.unwrap());
                    server_mapping = true;
                } else if event.endpoint == resumed_endpoint {
                    assert_eq!(event.related_session, client_session.unwrap());
                    client_mapping = true;
                }
            }
            if event.buffer_token != 0 {
                assert_eq!(
                    rnet_game_buffer_release(runtime, event.buffer_token),
                    RNET_OK
                );
            }
            if event.aux_buffer_token != 0 {
                assert_eq!(
                    rnet_game_buffer_release(runtime, event.aux_buffer_token),
                    RNET_OK
                );
            }
        }
    }
    assert!(server_mapping && client_mapping);
    assert_eq!(rnet_game_runtime_stop(runtime, 100), RNET_OK);
    assert_eq!(rnet_game_runtime_destroy(runtime), RNET_E_INVALID_STATE);
    assert_eq!(rnet_game_buffer_release(runtime, message_token), RNET_OK);
    assert_eq!(rnet_game_runtime_destroy(runtime), RNET_OK);
}

#[test]
fn realtime_flush_validates_handles_and_output_even_at_zero_capacity() {
    let mut forwarded = usize::MAX;
    assert_eq!(
        unsafe { rnet_game_flush_realtime(0, 0, &mut forwarded) },
        RNET_E_INVALID_HANDLE
    );
    assert_eq!(forwarded, 0);
    assert_eq!(
        unsafe { rnet_game_flush_realtime(0, 0, std::ptr::null_mut()) },
        RNET_E_INVALID_ARGUMENT
    );
    let mut runtime = 0;
    assert_eq!(
        unsafe {
            rnet_game_runtime_create(&RnetGameConfig::default(), std::ptr::null(), &mut runtime)
        },
        RNET_OK
    );
    assert_eq!(
        unsafe { rnet_game_flush_realtime(runtime, usize::MAX, &mut forwarded) },
        RNET_OK
    );
    assert_eq!(forwarded, 0);
    assert_eq!(
        unsafe { rnet_game_send_latest_with_tick(runtime, 0, 0, slice(b""), 0) },
        RNET_E_INVALID_HANDLE
    );
    assert_eq!(
        unsafe {
            rnet_game_send_latest_with_tick(
                runtime,
                0,
                0,
                RnetSlice {
                    ptr: std::ptr::null(),
                    len: 1,
                },
                0,
            )
        },
        RNET_E_INVALID_ARGUMENT
    );
    assert_eq!(rnet_game_runtime_stop(runtime, 0), RNET_OK);
    assert_eq!(
        unsafe { rnet_game_flush_realtime(runtime, 1, &mut forwarded) },
        RNET_OK
    );
    assert_eq!(forwarded, 0);
    assert_eq!(rnet_game_runtime_destroy(runtime), RNET_OK);
    forwarded = usize::MAX;
    assert_eq!(
        unsafe { rnet_game_flush_realtime(runtime, 0, &mut forwarded) },
        RNET_E_INVALID_HANDLE
    );
    assert_eq!(forwarded, 0);
}
