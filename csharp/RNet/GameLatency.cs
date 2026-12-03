using System.Runtime.InteropServices;

namespace RNet;

/// <summary>Transport/logging latency category; distinct from game heartbeat RTT.</summary>
public enum LatencyKind : uint {
    /// <summary>TCP connection setup.</summary>
    Connect = 1,
    /// <summary>Authenticated cryptographic handshake.</summary>
    CryptoHandshake = 2,
    /// <summary>Application authorization wait.</summary>
    AuthWait = 3,
    /// <summary>Transport send queue wait.</summary>
    SendQueue = 4,
    /// <summary>Transport event queue wait.</summary>
    EventQueue = 5,
    /// <summary>KCP acknowledgement RTT.</summary>
    KcpRtt = 6,
    /// <summary>KCP update deadline lateness.</summary>
    KcpUpdateDelay = 7,
    /// <summary>Runtime logger callback duration.</summary>
    LoggerCallback = 8
}

/// <summary>Per-kind histogram percentiles in microseconds; zero samples means unavailable.</summary>
[StructLayout(LayoutKind.Sequential)]
public struct LatencyMetric {
    internal uint Size;
    /// <summary>Measured operation; do not combine values from different kinds.</summary>
    public LatencyKind Kind;
    /// <summary>Number of recorded observations in this cumulative or interval snapshot.</summary>
    public ulong SampleCount;
    /// <summary>Approximate median microseconds.</summary>
    public ulong P50Microseconds;
    /// <summary>Approximate 90th percentile microseconds.</summary>
    public ulong P90Microseconds;
    /// <summary>Approximate 95th percentile microseconds.</summary>
    public ulong P95Microseconds;
    /// <summary>Approximate 99th percentile microseconds.</summary>
    public ulong P99Microseconds;
    /// <summary>Approximate 99.9th percentile microseconds.</summary>
    public ulong P999Microseconds;
    /// <summary>Largest observed microseconds.</summary>
    public ulong MaxMicroseconds;
}

public sealed unsafe partial class GameRuntime {
    /// <summary>Reads game transport/logger latency histograms; separate from heartbeat RTT.</summary>
    /// <param name="drainWindow">True rotates interval buckets without resetting cumulative totals;
    /// false reads lifetime totals. Concurrent observations are not one globally atomic snapshot.</param>
    public LatencyMetric[] LatencyMetrics(bool drainWindow = false) {
        using var h = Lease();
        uint drain = drainWindow ? 1u : 0u;
        Native.Check(Native.rnet_game_latency_snapshot(h.Value, null, 0, out var count, drain));
        var metrics = new LatencyMetric[checked((int)count)];
        fixed (LatencyMetric* ptr = metrics) Native.Check(Native.rnet_game_latency_snapshot(h.Value, ptr, count, out _, drain));
        return metrics;
    }
    /// <summary>Attempts ordinary/priority messages without polling timers/events. Continue positive-capacity Poll.</summary>
    /// <param name="capacity">Maximum forwarding attempts; zero only validates the runtime.</param>
    /// <returns>Transport admissions, not peer delivery. Backpressure retains pending work.</returns>
    public nuint FlushScheduled(nuint capacity) {
        using var h = Lease();
        Native.Check(Native.rnet_game_flush_scheduled(h.Value, capacity, out var forwarded));
        return forwarded;
    }
}
