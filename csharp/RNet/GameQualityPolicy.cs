namespace RNet;

/// <summary>Game network-quality thresholds; all values explicit, including zero ceilings.
/// RTT/jitter are microseconds; loss/retransmission are per-mille (10=1%). Ordered inclusive
/// excellent/good/fair bounds; larger values are Poor. Configurations are copied at creation.</summary>
public sealed class GameQualityPolicy {
    /// <summary>Positive authenticated heartbeat sample minimum before grading.</summary>
    public ulong MinimumRTTSamples { get; init; } = 3;
    /// <summary>Recent UDP positions needed for loss grading, 1..64.</summary>
    public uint MinimumUDPPackets { get; init; } = 16;
    /// <summary>Recent KCP transmissions needed for retransmission grading, 1..128.</summary>
    public uint MinimumKCPSegments { get; init; } = 16;
    /// <summary>Inclusive excellent rtt ceiling in microseconds; excellent &lt;= good &lt;= fair. Zero is valid.</summary>
    public ulong ExcellentRTTUs { get; init; } = 80000;
    /// <summary>Inclusive good rtt ceiling in microseconds; excellent &lt;= good &lt;= fair. Zero is valid.</summary>
    public ulong GoodRTTUs { get; init; } = 150000;
    /// <summary>Inclusive fair rtt ceiling in microseconds; excellent &lt;= good &lt;= fair. Zero is valid.</summary>
    public ulong FairRTTUs { get; init; } = 250000;
    /// <summary>Inclusive excellent jitter ceiling in microseconds; excellent &lt;= good &lt;= fair. Zero is valid.</summary>
    public ulong ExcellentJitterUs { get; init; } = 15000;
    /// <summary>Inclusive good jitter ceiling in microseconds; excellent &lt;= good &lt;= fair. Zero is valid.</summary>
    public ulong GoodJitterUs { get; init; } = 35000;
    /// <summary>Inclusive fair jitter ceiling in microseconds; excellent &lt;= good &lt;= fair. Zero is valid.</summary>
    public ulong FairJitterUs { get; init; } = 70000;
    /// <summary>Inclusive excellent udp_loss ratio in thousandths, 0..1000; thresholds must be ordered.</summary>
    public uint ExcellentUDPLossPerMille { get; init; } = 10;
    /// <summary>Inclusive good udp_loss ratio in thousandths, 0..1000; thresholds must be ordered.</summary>
    public uint GoodUDPLossPerMille { get; init; } = 30;
    /// <summary>Inclusive fair udp_loss ratio in thousandths, 0..1000; thresholds must be ordered.</summary>
    public uint FairUDPLossPerMille { get; init; } = 100;
    /// <summary>Inclusive excellent kcp_retransmission ratio in thousandths, 0..1000; thresholds must be ordered.</summary>
    public uint ExcellentKCPRetransmissionPerMille { get; init; } = 10;
    /// <summary>Inclusive good kcp_retransmission ratio in thousandths, 0..1000; thresholds must be ordered.</summary>
    public uint GoodKCPRetransmissionPerMille { get; init; } = 50;
    /// <summary>Inclusive fair kcp_retransmission ratio in thousandths, 0..1000; thresholds must be ordered.</summary>
    public uint FairKCPRetransmissionPerMille { get; init; } = 150;
    internal unsafe Native.QualityPolicy ToNative() => new() {
        Size = (uint)sizeof(Native.QualityPolicy), Abi = Native.AbiVersion,
        MinimumRTTSamples = MinimumRTTSamples,
        MinimumUDPPackets = MinimumUDPPackets,
        MinimumKCPSegments = MinimumKCPSegments,
        ExcellentRTTUs = ExcellentRTTUs,
        GoodRTTUs = GoodRTTUs,
        FairRTTUs = FairRTTUs,
        ExcellentJitterUs = ExcellentJitterUs,
        GoodJitterUs = GoodJitterUs,
        FairJitterUs = FairJitterUs,
        ExcellentUDPLossPerMille = ExcellentUDPLossPerMille,
        GoodUDPLossPerMille = GoodUDPLossPerMille,
        FairUDPLossPerMille = FairUDPLossPerMille,
        ExcellentKCPRetransmissionPerMille = ExcellentKCPRetransmissionPerMille,
        GoodKCPRetransmissionPerMille = GoodKCPRetransmissionPerMille,
        FairKCPRetransmissionPerMille = FairKCPRetransmissionPerMille,
    };
}
