//! Exact current C layout for custom game network-quality thresholds.
use crate::abi::RNET_ABI_VERSION;
use crate::registry::{ffi_status, invalid_argument};
use rnet_core::{ErrorCode, Result, RnetError};
use rnet_game::QualityPolicy;
use std::{mem::size_of, time::Duration};

/// Initialize with rnet_game_quality_policy_init, then override thresholds.
/// Copied during runtime creation; all fields are explicit, including zero ceilings.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RnetGameQualityPolicy {
    /// Exact sizeof this layout.
    pub struct_size: u32,
    /// Must equal RNET_ABI_VERSION.
    pub abi_version: u32,
    /// Positive authenticated heartbeat sample minimum before grading.
    pub minimum_rtt_samples: u64,
    /// Recent UDP positions needed for loss grading, 1..64.
    pub minimum_udp_packets: u32,
    /// Recent KCP transmissions needed for retransmission grading, 1..128.
    pub minimum_kcp_segments: u32,
    /// Inclusive excellent rtt ceiling in microseconds; excellent <= good <= fair. Zero is valid.
    pub excellent_rtt_us: u64,
    /// Inclusive good rtt ceiling in microseconds; excellent <= good <= fair. Zero is valid.
    pub good_rtt_us: u64,
    /// Inclusive fair rtt ceiling in microseconds; excellent <= good <= fair. Zero is valid.
    pub fair_rtt_us: u64,
    /// Inclusive excellent jitter ceiling in microseconds; excellent <= good <= fair. Zero is valid.
    pub excellent_jitter_us: u64,
    /// Inclusive good jitter ceiling in microseconds; excellent <= good <= fair. Zero is valid.
    pub good_jitter_us: u64,
    /// Inclusive fair jitter ceiling in microseconds; excellent <= good <= fair. Zero is valid.
    pub fair_jitter_us: u64,
    /// Inclusive excellent udp_loss ratio in thousandths, 0..1000; thresholds must be ordered.
    pub excellent_udp_loss_per_mille: u32,
    /// Inclusive good udp_loss ratio in thousandths, 0..1000; thresholds must be ordered.
    pub good_udp_loss_per_mille: u32,
    /// Inclusive fair udp_loss ratio in thousandths, 0..1000; thresholds must be ordered.
    pub fair_udp_loss_per_mille: u32,
    /// Inclusive excellent kcp_retransmission ratio in thousandths, 0..1000; thresholds must be ordered.
    pub excellent_kcp_retransmission_per_mille: u32,
    /// Inclusive good kcp_retransmission ratio in thousandths, 0..1000; thresholds must be ordered.
    pub good_kcp_retransmission_per_mille: u32,
    /// Inclusive fair kcp_retransmission ratio in thousandths, 0..1000; thresholds must be ordered.
    pub fair_kcp_retransmission_per_mille: u32,
}
impl Default for RnetGameQualityPolicy {
    fn default() -> Self {
        let defaults = QualityPolicy::default();
        Self {
            struct_size: size_of::<Self>() as u32,
            abi_version: RNET_ABI_VERSION,
            minimum_rtt_samples: defaults.minimum_rtt_samples,
            minimum_udp_packets: u32::from(defaults.minimum_udp_packets),
            minimum_kcp_segments: u32::from(defaults.minimum_kcp_segments),
            excellent_rtt_us: defaults.excellent_rtt.as_micros() as u64,
            good_rtt_us: defaults.good_rtt.as_micros() as u64,
            fair_rtt_us: defaults.fair_rtt.as_micros() as u64,
            excellent_jitter_us: defaults.excellent_jitter.as_micros() as u64,
            good_jitter_us: defaults.good_jitter.as_micros() as u64,
            fair_jitter_us: defaults.fair_jitter.as_micros() as u64,
            excellent_udp_loss_per_mille: u32::from(defaults.excellent_udp_loss_per_mille),
            good_udp_loss_per_mille: u32::from(defaults.good_udp_loss_per_mille),
            fair_udp_loss_per_mille: u32::from(defaults.fair_udp_loss_per_mille),
            excellent_kcp_retransmission_per_mille: u32::from(
                defaults.excellent_kcp_retransmission_per_mille,
            ),
            good_kcp_retransmission_per_mille: u32::from(
                defaults.good_kcp_retransmission_per_mille,
            ),
            fair_kcp_retransmission_per_mille: u32::from(
                defaults.fair_kcp_retransmission_per_mille,
            ),
        }
    }
}
impl RnetGameQualityPolicy {
    pub(crate) fn policy(self) -> Result<QualityPolicy> {
        let invalid = || {
            RnetError::new(
                ErrorCode::InvalidArgument,
                "quality policy value exceeds field range",
            )
        };
        Ok(QualityPolicy {
            minimum_rtt_samples: self.minimum_rtt_samples,
            minimum_udp_packets: self.minimum_udp_packets.try_into().map_err(|_| invalid())?,
            minimum_kcp_segments: self
                .minimum_kcp_segments
                .try_into()
                .map_err(|_| invalid())?,
            excellent_rtt: Duration::from_micros(self.excellent_rtt_us),
            good_rtt: Duration::from_micros(self.good_rtt_us),
            fair_rtt: Duration::from_micros(self.fair_rtt_us),
            excellent_jitter: Duration::from_micros(self.excellent_jitter_us),
            good_jitter: Duration::from_micros(self.good_jitter_us),
            fair_jitter: Duration::from_micros(self.fair_jitter_us),
            excellent_udp_loss_per_mille: self
                .excellent_udp_loss_per_mille
                .try_into()
                .map_err(|_| invalid())?,
            good_udp_loss_per_mille: self
                .good_udp_loss_per_mille
                .try_into()
                .map_err(|_| invalid())?,
            fair_udp_loss_per_mille: self
                .fair_udp_loss_per_mille
                .try_into()
                .map_err(|_| invalid())?,
            excellent_kcp_retransmission_per_mille: self
                .excellent_kcp_retransmission_per_mille
                .try_into()
                .map_err(|_| invalid())?,
            good_kcp_retransmission_per_mille: self
                .good_kcp_retransmission_per_mille
                .try_into()
                .map_err(|_| invalid())?,
            fair_kcp_retransmission_per_mille: self
                .fair_kcp_retransmission_per_mille
                .try_into()
                .map_err(|_| invalid())?,
        })
    }
}

#[no_mangle]
/// Writes the current default thresholds and exact layout header.
/// # Safety
/// out must point to aligned writable storage for the complete current structure.
pub unsafe extern "C" fn rnet_game_quality_policy_init(out: *mut RnetGameQualityPolicy) -> i32 {
    ffi_status(|| {
        if out.is_null() {
            return invalid_argument("quality policy output is null");
        }
        unsafe { out.write(RnetGameQualityPolicy::default()) };
        Ok(())
    })
}
