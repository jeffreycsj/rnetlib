use super::export_events;
use crate::abi::{RnetEvent, RNET_E_INTERNAL_PANIC, RNET_OK};
use crate::registry::{ffi_status, runtime_entry};
use crate::RnetConfig;
use crate::{rnet_buffer_release, rnet_runtime_create, rnet_runtime_destroy, rnet_runtime_stop};
use rnet_core::{Event, EventType};

#[test]
fn panic_after_first_export_preserves_releasable_prefix() {
    let mut runtime = 0;
    assert_eq!(
        unsafe { rnet_runtime_create(&RnetConfig::default(), std::ptr::null(), &mut runtime) },
        RNET_OK
    );
    let mut outputs = [RnetEvent::default(), RnetEvent::default()];
    let mut count = 0;
    let mut first = Some({
        let mut event = Event::simple(EventType::Message);
        event.data = b"owned".to_vec();
        event
    });
    let status = ffi_status(|| {
        let entry = runtime_entry(runtime)?;
        let events = std::iter::from_fn(move || match first.take() {
            Some(event) => Some(event),
            None => panic!("failure while obtaining next event"),
        });
        unsafe { export_events(&entry, runtime, events, outputs.as_mut_ptr(), &mut count) };
        Ok(())
    });
    assert_eq!(status, RNET_E_INTERNAL_PANIC);
    // Always clean up before asserting the reported ownership count.
    assert_ne!(outputs[0].buffer_token, 0);
    assert_eq!(
        rnet_buffer_release(runtime, outputs[0].buffer_token),
        RNET_OK
    );
    assert_eq!(rnet_runtime_stop(runtime, 0), RNET_OK);
    assert_eq!(rnet_runtime_destroy(runtime), RNET_OK);
    assert_eq!(count, 1, "panic hid an exported token from the caller");
    assert_eq!(outputs[1].buffer_token, 0);
}
