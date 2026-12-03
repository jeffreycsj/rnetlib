//! Session and endpoint control entry points for the high-level game API.

use crate::game_registry;
use crate::registry::{ffi_status, invalid_argument};

#[no_mangle]
/// Explicitly closes session, drops staged work and revokes its resume state; keeps listener.
pub extern "C" fn rnet_game_session_close(runtime: u64, session: u64) -> i32 {
    ffi_status(|| {
        game_registry::lease(runtime)?
            .runtime
            .close_session(session)
    })
}

#[no_mangle]
/// Closes endpoint and owned sessions, discarding their staged work/resume state.
pub extern "C" fn rnet_game_endpoint_close(runtime: u64, endpoint: u64) -> i32 {
    ffi_status(|| {
        game_registry::lease(runtime)?
            .runtime
            .close_endpoint(endpoint)
    })
}

#[no_mangle]
/// Server queues key rotation; wait for SECURITY_CHANGED with REKEY operation for local commit.
pub extern "C" fn rnet_game_rekey(runtime: u64, session: u64) -> i32 {
    ffi_status(|| game_registry::lease(runtime)?.runtime.rekey(session))
}

#[no_mangle]
/// Server requests encrypted=0/1; clients automatically follow after the protected barrier.
/// Disabling requires runtime plaintext opt-in; plaintext business data lacks integrity.
/// Wait for SECURITY_CHANGED to observe local commit; admission is not peer completion.
/// An already active mode may be a no-op without a new event.
pub extern "C" fn rnet_game_security_set(runtime: u64, session: u64, encrypted: u32) -> i32 {
    ffi_status(|| {
        if encrypted > 1 {
            return invalid_argument("encrypted must be zero or one");
        }
        game_registry::lease(runtime)?
            .runtime
            .set_encryption(session, encrypted == 1)
    })
}

#[no_mangle]
/// Attempts at most capacity ordinary/priority messages; reports transport admissions,
/// not delivery. Backpressure retains pending work. Zero validates the handle without
/// sending. Does not drive timers or consume events; continue positive-capacity poll.
/// May wait for the game poll lock. Errors zero out_forwarded except when it is null.
///
/// # Safety
/// out_forwarded must point to aligned writable size_t storage for this call.
pub unsafe extern "C" fn rnet_game_flush_scheduled(
    runtime: u64,
    capacity: usize,
    out_forwarded: *mut usize,
) -> i32 {
    ffi_status(|| {
        if out_forwarded.is_null() {
            return invalid_argument("scheduled flush output is null");
        }
        unsafe { out_forwarded.write(0) };
        let forwarded = game_registry::lease(runtime)?
            .runtime
            .flush_scheduled(capacity);
        unsafe { out_forwarded.write(forwarded) };
        Ok(())
    })
}
