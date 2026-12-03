use rnet::*;
use std::mem::size_of;

#[test]
fn quality_and_resume_configuration_validate_exact_boundaries() {
    unsafe {
        let mut policy = RnetGameQualityPolicy::default();
        assert_eq!(rnet_game_quality_policy_init(&mut policy), RNET_OK);
        assert_eq!(
            policy.struct_size as usize,
            size_of::<RnetGameQualityPolicy>()
        );
        assert_eq!(policy.minimum_rtt_samples, 3);
        assert_eq!(policy.excellent_rtt_us, 80_000);
        let mut config = RnetGameConfig {
            quality_policy: &policy,
            resume_ticket_ttl_ms: 300_001,
            max_resume_tickets: 1,
            ..RnetGameConfig::default()
        };
        let mut runtime = 0;
        assert_eq!(
            rnet_game_runtime_create(&config, std::ptr::null(), &mut runtime),
            RNET_E_INVALID_ARGUMENT
        );
        config.resume_ticket_ttl_ms = 1;
        for invalid in 0..5 {
            policy = RnetGameQualityPolicy::default();
            match invalid {
                0 => policy.minimum_udp_packets = 65,
                1 => policy.minimum_kcp_segments = 129,
                2 => policy.excellent_rtt_us = policy.good_rtt_us + 1,
                3 => policy.fair_udp_loss_per_mille = 1001,
                _ => policy.struct_size -= 1,
            }
            config.quality_policy = &policy;
            assert_eq!(
                rnet_game_runtime_create(&config, std::ptr::null(), &mut runtime),
                RNET_E_INVALID_ARGUMENT
            );
            assert_eq!(runtime, 0);
        }
        policy = RnetGameQualityPolicy::default();
        policy.minimum_rtt_samples = 1;
        policy.excellent_rtt_us = 0; // exact zero is a useful strict threshold, not fallback
        config.quality_policy = &policy;
        assert_eq!(
            rnet_game_runtime_create(&config, std::ptr::null(), &mut runtime),
            RNET_OK
        );
        assert_eq!(rnet_game_runtime_stop(runtime, 0), RNET_OK);
        assert_eq!(rnet_game_runtime_destroy(runtime), RNET_OK);
    }
}
