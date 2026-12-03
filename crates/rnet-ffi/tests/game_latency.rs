use rnet::*;

#[test]
fn game_flush_and_latency_validate_handles_and_do_not_drain_on_size_query() {
    unsafe {
        let mut runtime = 0;
        assert_eq!(
            rnet_game_runtime_create(&RnetGameConfig::default(), std::ptr::null(), &mut runtime),
            RNET_OK
        );
        let mut count = 999;
        assert_eq!(rnet_game_flush_scheduled(runtime, 0, &mut count), RNET_OK);
        assert_eq!(count, 0);
        assert_eq!(
            rnet_game_flush_scheduled(runtime, 1, std::ptr::null_mut()),
            RNET_E_INVALID_ARGUMENT
        );
        assert_eq!(
            rnet_game_latency_snapshot(runtime, std::ptr::null_mut(), 0, &mut count, 1),
            RNET_OK
        );
        assert_eq!(count, 8);
        assert_eq!(
            rnet_game_latency_snapshot(runtime, std::ptr::null_mut(), 8, &mut count, 0),
            RNET_E_INVALID_ARGUMENT
        );
        let mut metrics: [RnetLatencyMetric; 8] = std::mem::zeroed();
        assert_eq!(
            rnet_game_latency_snapshot(runtime, metrics.as_mut_ptr(), 7, &mut count, 1),
            RNET_E_INVALID_ARGUMENT
        );
        assert_eq!(
            rnet_game_latency_snapshot(runtime, metrics.as_mut_ptr(), 8, &mut count, 0),
            RNET_OK
        );
        assert!(metrics
            .iter()
            .enumerate()
            .all(|(i, m)| m.kind == i as u32 + 1));
        assert_eq!(rnet_game_runtime_stop(runtime, 0), RNET_OK);
        assert_eq!(rnet_game_runtime_destroy(runtime), RNET_OK);
        assert_eq!(
            rnet_game_flush_scheduled(runtime, 0, &mut count),
            RNET_E_INVALID_HANDLE
        );
        assert_eq!(count, 0);
        assert_eq!(
            rnet_game_latency_snapshot(runtime, metrics.as_mut_ptr(), 8, &mut count, 0),
            RNET_E_INVALID_HANDLE
        );
    }
}
