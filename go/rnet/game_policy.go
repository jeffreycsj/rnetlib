package rnet

/*
#include "native.h"
*/
import "C"

// GameQualityPolicy grades authenticated heartbeat RTT/jitter and transport-specific
// UDP gaps/KCP retransmissions. Initialize with DefaultGameQualityPolicy. Zero
// ceilings are explicit, not defaults. Thresholds must be ordered and ratios <=1000.
type GameQualityPolicy struct {
	// MinimumRTTSamples Positive authenticated heartbeat sample minimum before grading.
	MinimumRTTSamples uint64
	// MinimumUDPPackets Recent UDP positions needed for loss grading, 1..64.
	MinimumUDPPackets uint32
	// MinimumKCPSegments Recent KCP transmissions needed for retransmission grading, 1..128.
	MinimumKCPSegments uint32
	// ExcellentRTTUs Inclusive excellent rtt ceiling in microseconds; excellent <= good <= fair. Zero is valid.
	ExcellentRTTUs uint64
	// GoodRTTUs Inclusive good rtt ceiling in microseconds; excellent <= good <= fair. Zero is valid.
	GoodRTTUs uint64
	// FairRTTUs Inclusive fair rtt ceiling in microseconds; excellent <= good <= fair. Zero is valid.
	FairRTTUs uint64
	// ExcellentJitterUs Inclusive excellent jitter ceiling in microseconds; excellent <= good <= fair. Zero is valid.
	ExcellentJitterUs uint64
	// GoodJitterUs Inclusive good jitter ceiling in microseconds; excellent <= good <= fair. Zero is valid.
	GoodJitterUs uint64
	// FairJitterUs Inclusive fair jitter ceiling in microseconds; excellent <= good <= fair. Zero is valid.
	FairJitterUs uint64
	// ExcellentUDPLossPerMille Inclusive excellent udp_loss ratio in thousandths, 0..1000; thresholds must be ordered.
	ExcellentUDPLossPerMille uint32
	// GoodUDPLossPerMille Inclusive good udp_loss ratio in thousandths, 0..1000; thresholds must be ordered.
	GoodUDPLossPerMille uint32
	// FairUDPLossPerMille Inclusive fair udp_loss ratio in thousandths, 0..1000; thresholds must be ordered.
	FairUDPLossPerMille uint32
	// ExcellentKCPRetransmissionPerMille Inclusive excellent kcp_retransmission ratio in thousandths, 0..1000; thresholds must be ordered.
	ExcellentKCPRetransmissionPerMille uint32
	// GoodKCPRetransmissionPerMille Inclusive good kcp_retransmission ratio in thousandths, 0..1000; thresholds must be ordered.
	GoodKCPRetransmissionPerMille uint32
	// FairKCPRetransmissionPerMille Inclusive fair kcp_retransmission ratio in thousandths, 0..1000; thresholds must be ordered.
	FairKCPRetransmissionPerMille uint32
}

// DefaultGameQualityPolicy returns the same thresholds as Rust.
func DefaultGameQualityPolicy() GameQualityPolicy {
	return GameQualityPolicy{
		MinimumRTTSamples:                  3,
		MinimumUDPPackets:                  16,
		MinimumKCPSegments:                 16,
		ExcellentRTTUs:                     80000,
		GoodRTTUs:                          150000,
		FairRTTUs:                          250000,
		ExcellentJitterUs:                  15000,
		GoodJitterUs:                       35000,
		FairJitterUs:                       70000,
		ExcellentUDPLossPerMille:           10,
		GoodUDPLossPerMille:                30,
		FairUDPLossPerMille:                100,
		ExcellentKCPRetransmissionPerMille: 10,
		GoodKCPRetransmissionPerMille:      50,
		FairKCPRetransmissionPerMille:      150,
	}
}
func (p GameQualityPolicy) native() C.rnet_game_quality_policy_t {
	return C.rnet_game_quality_policy_t{struct_size: C.uint32_t(C.sizeof_rnet_game_quality_policy_t), abi_version: C.RNET_ABI_VERSION,
		minimum_rtt_samples:                    C.uint64_t(p.MinimumRTTSamples),
		minimum_udp_packets:                    C.uint32_t(p.MinimumUDPPackets),
		minimum_kcp_segments:                   C.uint32_t(p.MinimumKCPSegments),
		excellent_rtt_us:                       C.uint64_t(p.ExcellentRTTUs),
		good_rtt_us:                            C.uint64_t(p.GoodRTTUs),
		fair_rtt_us:                            C.uint64_t(p.FairRTTUs),
		excellent_jitter_us:                    C.uint64_t(p.ExcellentJitterUs),
		good_jitter_us:                         C.uint64_t(p.GoodJitterUs),
		fair_jitter_us:                         C.uint64_t(p.FairJitterUs),
		excellent_udp_loss_per_mille:           C.uint32_t(p.ExcellentUDPLossPerMille),
		good_udp_loss_per_mille:                C.uint32_t(p.GoodUDPLossPerMille),
		fair_udp_loss_per_mille:                C.uint32_t(p.FairUDPLossPerMille),
		excellent_kcp_retransmission_per_mille: C.uint32_t(p.ExcellentKCPRetransmissionPerMille),
		good_kcp_retransmission_per_mille:      C.uint32_t(p.GoodKCPRetransmissionPerMille),
		fair_kcp_retransmission_per_mille:      C.uint32_t(p.FairKCPRetransmissionPerMille),
	}
}
