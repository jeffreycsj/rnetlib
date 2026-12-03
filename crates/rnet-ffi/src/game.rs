//! C entry points for the high-level game session API.

use crate::abi::{RnetClientSecurity, RnetLogger, RnetSlice};
use crate::game_abi::{
    RnetGameSendOptions, RNET_GAME_PRIORITY_CRITICAL, RNET_GAME_PRIORITY_HIGH,
    RNET_GAME_PRIORITY_LOW, RNET_GAME_PRIORITY_NORMAL,
};
use crate::game_config_abi::RnetGameConfig;
use crate::game_registry;
use crate::observe::build_game_logger;
use crate::registry::{
    copy_key, ffi_status, invalid_argument, validate_struct, with_borrowed_slice,
};
use crate::runtime::runtime_config;
use rnet_core::{ErrorCode, Result, RnetError};
use rnet_game::{
    GamePriority, GameRuntime, GameRuntimeConfig, GameSendOptions, RealtimeQueueConfig,
    ScheduledQueueConfig,
};
use rnet_security::Keypair;
use rnet_transport::ClientSecurity;
use std::mem::size_of;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use zeroize::Zeroizing;

#[no_mangle]
/// # Safety
/// `out` must point to writable storage for one complete configuration.
/// Writes game defaults to required out, including layout headers; customize after this call.
pub unsafe extern "C" fn rnet_game_config_init(out: *mut RnetGameConfig) -> i32 {
    ffi_status(|| {
        if out.is_null() {
            return invalid_argument("game config output is null");
        }
        unsafe { out.write(RnetGameConfig::default()) };
        Ok(())
    })
}

#[no_mangle]
/// Creates a game runtime with queue budgets, optional client identity and structured logging.
///
/// # Safety
/// Configuration and output pointers must be valid for the call. Logger/verifier callbacks
/// and their user data must remain thread-safe and valid until runtime destruction.
/// Creates a game runtime from required config and writes required out handle.
/// NULL client creates server-only usage. Keys/config copied; callbacks must
/// outlive destruction. Both peers must continue polling to drive game state and timers.
pub unsafe extern "C" fn rnet_game_runtime_create(
    config: *const RnetGameConfig,
    client: *const RnetClientSecurity,
    out: *mut u64,
) -> i32 {
    ffi_status(|| {
        if config.is_null() || out.is_null() {
            return invalid_argument("game config and output must be non-null");
        }
        let config = unsafe { crate::registry::read_config(config) }?;
        let defaults = GameRuntimeConfig::production();
        let realtime = RealtimeQueueConfig {
            max_queued_bytes: usize_override(
                config.realtime_max_queued_bytes,
                defaults.realtime_queue.max_queued_bytes,
            )?,
            max_session_queued_bytes: usize_override(
                config.realtime_max_session_queued_bytes,
                defaults.realtime_queue.max_session_queued_bytes,
            )?,
            max_keys_per_session: usize_override(
                config.realtime_max_keys_per_session,
                defaults.realtime_queue.max_keys_per_session,
            )?,
            flush_batch: usize_override(
                config.realtime_flush_batch,
                defaults.realtime_queue.flush_batch,
            )?,
        };
        let scheduled = ScheduledQueueConfig {
            max_queued_bytes: usize_override(
                config.scheduled_max_queued_bytes,
                defaults.scheduled_queue.max_queued_bytes,
            )?,
            max_session_queued_bytes: usize_override(
                config.scheduled_max_session_queued_bytes,
                defaults.scheduled_queue.max_session_queued_bytes,
            )?,
            max_queued_messages: usize_override(
                config.scheduled_max_queued_messages,
                defaults.scheduled_queue.max_queued_messages,
            )?,
            flush_batch: usize_override(
                config.scheduled_flush_batch,
                defaults.scheduled_queue.flush_batch,
            )?,
        };
        unsafe {
            create_game_runtime_from_config(
                config,
                (realtime, scheduled),
                client,
                config.logger,
                out,
            )
        }
    })
}

fn usize_override(value: u64, default: usize) -> Result<usize> {
    if value == 0 {
        return Ok(default);
    }
    usize::try_from(value)
        .map_err(|_| RnetError::new(ErrorCode::InvalidArgument, "game queue limit exceeds usize"))
}

unsafe fn create_game_runtime_from_config(
    config: RnetGameConfig,
    queues: (RealtimeQueueConfig, ScheduledQueueConfig),
    client: *const RnetClientSecurity,
    logger: *const RnetLogger,
    out: *mut u64,
) -> Result<()> {
    if config.reserved != 0 || config.allow_plaintext_business_data > 1 {
        return invalid_argument("invalid game config flags");
    }
    let mut settings = GameRuntimeConfig::production()
        .allow_plaintext_business_data(config.allow_plaintext_business_data == 1);
    settings = settings
        .with_realtime_queue(queues.0)
        .with_scheduled_queue(queues.1);
    if !config.network_config.is_null() {
        let network = unsafe { crate::registry::read_config(config.network_config) }?;
        if !network.logger.is_null() {
            return invalid_argument("use game config.logger instead of network config.logger");
        }
        settings.network = runtime_config(network)?;
        settings
            .network
            .security_policy
            .allow_plaintext_business_data = config.allow_plaintext_business_data == 1;
    }
    if config.heartbeat_interval_ms != 0 || config.heartbeat_timeout_ms != 0 {
        settings = settings.with_heartbeat(
            Duration::from_millis(u64::from(config.heartbeat_interval_ms)),
            Duration::from_millis(u64::from(config.heartbeat_timeout_ms)),
        );
    }
    if config.resume_ticket_ttl_ms != 0 {
        settings.resume_ticket_ttl = Duration::from_millis(config.resume_ticket_ttl_ms);
    }
    settings.max_resume_tickets =
        usize_override(config.max_resume_tickets, settings.max_resume_tickets)?;
    if !config.quality_policy.is_null() {
        settings.quality_policy =
            unsafe { crate::registry::read_config(config.quality_policy) }?.policy()?;
    }
    let ffi_identity = Arc::new(AtomicU64::new(0));
    let game_logger = unsafe { build_game_logger(logger, Arc::clone(&ffi_identity)) }?;
    let runtime = if client.is_null() {
        GameRuntime::new(settings)?
    } else {
        let security = unsafe { client_security(crate::registry::read_config(client)?) }?;
        GameRuntime::new_with_client_security(settings, security)?
    };
    let runtime = if let Some(logger) = game_logger {
        runtime.with_logger(logger)
    } else {
        runtime
    };
    let handle = game_registry::register(runtime);
    ffi_identity.store(handle, Ordering::Release);
    unsafe { out.write(handle) };
    Ok(())
}

unsafe fn client_security(client: RnetClientSecurity) -> Result<ClientSecurity> {
    validate_struct(
        client.struct_size,
        client.abi_version,
        size_of::<RnetClientSecurity>(),
    )?;
    let private = Zeroizing::new(unsafe { copy_key(client.local_private_key) }?);
    let key = Keypair::from_private(private.as_slice())
        .map_err(|error| RnetError::new(ErrorCode::CryptoError, error.to_string()))?;
    if let Some(verify) = client.verify_server {
        let user_data = client.user_data as usize;
        Ok(ClientSecurity::with_verifier(
            key,
            Arc::new(move |server_key| unsafe {
                let _guard = crate::registry::VerifyCallbackGuard::enter();
                verify(user_data as *mut _, server_key.as_ptr(), server_key.len()) != 0
            }),
        ))
    } else {
        let expected = unsafe { copy_key(client.expected_server_public_key) }?;
        Ok(ClientSecurity::pinned(key, expected.to_vec()))
    }
}

#[no_mangle]
/// # Safety
/// A nonempty identity must point to readable memory for the call. It is opaque and limited to
/// the game runtime's identity length; the resulting ticket is delivered as an event.
/// Server issues a single-use ticket for a ready session and copied identity (1..64 bytes).
/// Success admits the protected send; client obtains RESUME_TICKET asynchronously.
/// Treat ticket and identity as sensitive; preserve neither in logs.
pub unsafe extern "C" fn rnet_game_issue_resume_ticket(
    runtime: u64,
    session: u64,
    identity: RnetSlice,
) -> i32 {
    ffi_status(|| {
        let entry = game_registry::lease(runtime)?;
        unsafe {
            with_borrowed_slice(identity, |bytes| {
                entry.runtime.issue_resume_ticket(session, bytes)
            })
        }
    })
}

#[no_mangle]
/// # Safety
/// `out_port` must point to writable `uint16_t` storage.
/// Writes bound port of a live game endpoint to required out_port.
pub unsafe extern "C" fn rnet_game_endpoint_local_port(
    runtime: u64,
    endpoint: u64,
    out_port: *mut u16,
) -> i32 {
    ffi_status(|| {
        if out_port.is_null() {
            return invalid_argument("port output is null");
        }
        let port = game_registry::lease(runtime)?
            .runtime
            .endpoint_local_addr(endpoint)?
            .port();
        unsafe { out_port.write(port) };
        Ok(())
    })
}

#[no_mangle]
/// Answers server AUTH_REQUEST or RESUME_REQUEST: accept must be 0 or 1.
/// Authorizing does not complete negotiation; wait for SESSION_READY/SESSION_RESUMED.
pub extern "C" fn rnet_game_auth_decide(runtime: u64, session: u64, accept: u32) -> i32 {
    ffi_status(|| {
        if accept > 1 {
            return invalid_argument("accept must be zero or one");
        }
        game_registry::lease(runtime)?
            .runtime
            .auth_decide(session, accept == 1)
    })
}

#[no_mangle]
/// # Safety
/// A nonempty payload must point to readable memory for the call.
/// Copies opaque payload into the Normal game queue for a ready session.
/// Continued poll forwards it; success is admission, not delivery. No msg_type/stream_id
/// is required. Empty payload is valid; limits/backpressure may reject the call.
pub unsafe extern "C" fn rnet_game_send(runtime: u64, session: u64, payload: RnetSlice) -> i32 {
    ffi_status(|| {
        let entry = game_registry::lease(runtime)?;
        unsafe { with_borrowed_slice(payload, |bytes| entry.runtime.send(session, bytes)) }
    })
}

#[no_mangle]
/// Sends opaque business bytes with optional network metadata.
///
/// # Safety
/// A nonempty payload and `options` must point to readable memory for the call.
/// Like rnet_game_send with required ABI-initialized options; priority must be 1..4.
/// Sequence/tick/correlation are optional metadata; expiry applies only in game staging.
pub unsafe extern "C" fn rnet_game_send_ex(
    runtime: u64,
    session: u64,
    payload: RnetSlice,
    options: *const RnetGameSendOptions,
) -> i32 {
    ffi_status(|| {
        let options = unsafe { crate::registry::read_config(options) }?;
        if options.has_sequence > 1 || options.has_tick > 1 {
            return invalid_argument("game metadata presence flags must be zero or one");
        }
        let priority = match options.priority {
            RNET_GAME_PRIORITY_LOW => GamePriority::Low,
            RNET_GAME_PRIORITY_NORMAL => GamePriority::Normal,
            RNET_GAME_PRIORITY_HIGH => GamePriority::High,
            RNET_GAME_PRIORITY_CRITICAL => GamePriority::Critical,
            _ => return invalid_argument("unknown game send priority"),
        };
        let entry = game_registry::lease(runtime)?;
        unsafe {
            with_borrowed_slice(payload, |bytes| {
                entry.runtime.send_with_options(
                    session,
                    bytes,
                    GameSendOptions {
                        sequence: (options.has_sequence != 0).then_some(options.sequence),
                        tick: (options.has_tick != 0).then_some(options.tick),
                        correlation_id: options.correlation_id,
                        priority,
                        expires_after: (options.expiry_ms != 0)
                            .then(|| Duration::from_millis(options.expiry_ms)),
                    },
                )
            })
        }
    })
}

#[no_mangle]
/// Replaces an older unsent snapshot with the same session and key when possible.
///
/// # Safety
/// A nonempty payload must point to readable memory for the call.
/// Copies a replaceable snapshot for ready session/key (key zero is valid).
/// Same-key replacement is best effort, scoped to session. Continue polling to forward;
/// once the transport worker takes it, neither socket nor KCP queued data can be recalled.
pub unsafe extern "C" fn rnet_game_send_latest(
    runtime: u64,
    session: u64,
    key: u64,
    payload: RnetSlice,
) -> i32 {
    ffi_status(|| {
        let entry = game_registry::lease(runtime)?;
        unsafe {
            with_borrowed_slice(payload, |bytes| {
                entry.runtime.send_latest(session, key, bytes)
            })
        }
    })
}

#[no_mangle]
/// Copies a replaceable snapshot with an explicitly present simulation tick.
/// Uses the same ready-session, session-local key and queue limits as rnet_game_send_latest.
/// Tick is forwarded unchanged, including zero; replacement updates both payload and tick.
/// Use rnet_game_send_latest to omit tick. Tick is application metadata, not trusted time.
///
/// # Safety
/// A nonempty payload must point to readable memory for the call; it is copied before return.
pub unsafe extern "C" fn rnet_game_send_latest_with_tick(
    runtime: u64,
    session: u64,
    key: u64,
    payload: RnetSlice,
    tick: u32,
) -> i32 {
    ffi_status(|| {
        let entry = game_registry::lease(runtime)?;
        unsafe {
            with_borrowed_slice(payload, |bytes| {
                entry
                    .runtime
                    .send_latest_with_tick(session, key, bytes, Some(tick))
            })
        }
    })
}

#[no_mangle]
/// Attempts at most capacity staged realtime snapshots, reporting transport admissions.
/// Required out_forwarded is zeroed before handle validation; success is not peer delivery.
/// Zero capacity performs no sends but still validates runtime. Backpressure retains snapshots.
/// May wait for the shared poll lock. Does not drive timers or consume application events;
/// both peers must continue positive-capacity polling. A stopped runtime has no queued work.
///
/// # Safety
/// out_forwarded must point to aligned writable storage for one size_t for the entire call.
pub unsafe extern "C" fn rnet_game_flush_realtime(
    runtime: u64,
    capacity: usize,
    out_forwarded: *mut usize,
) -> i32 {
    ffi_status(|| {
        if out_forwarded.is_null() {
            return invalid_argument("realtime flush output is null");
        }
        unsafe { out_forwarded.write(0) };
        let entry = game_registry::lease(runtime)?;
        let forwarded = entry.runtime.flush_realtime(capacity);
        unsafe { out_forwarded.write(forwarded) };
        Ok(())
    })
}
