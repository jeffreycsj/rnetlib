using System.Runtime.InteropServices;

namespace RNet;

/// <summary>Cumulative counts by local scheduling class; the containing member identifies admissions or forwards.</summary>
[StructLayout(LayoutKind.Sequential)]
public struct GamePriorityCounters {
    /// <summary>Count for the Low scheduling class.</summary>
    public ulong Low;
    /// <summary>Count for the Normal scheduling class.</summary>
    public ulong Normal;
    /// <summary>Count for the High scheduling class.</summary>
    public ulong High;
    /// <summary>Count for the Critical scheduling class.</summary>
    public ulong Critical;
}

/// <summary>Runtime-wide priority staging gauges and cumulative outcomes. Delay is admission to transport,
/// in microseconds; zero samples means unavailable. Excludes transport-owned queued data.</summary>
[StructLayout(LayoutKind.Sequential)]
public struct GameScheduledQueue {
    internal uint Size, Abi;
    /// <summary>Current admitted messages awaiting forwarding or drop.</summary>
    public ulong QueuedMessages;
    /// <summary>Current payload plus worst-case game-envelope reservations.</summary>
    public ulong QueuedBytes;
    /// <summary>Cumulative staging byte/message budget rejections.</summary>
    public ulong AdmissionRejected;
    /// <summary>Cumulative messages expiring locally before forwarding.</summary>
    public ulong ExpiredDropped;
    /// <summary>Cumulative messages discarded on session cleanup/shutdown.</summary>
    public ulong ClosedDropped;
    /// <summary>Cumulative non-backpressure transport forwarding failures.</summary>
    public ulong SendFailed;
    /// <summary>Cumulative transport admissions, not deliveries.</summary>
    public ulong Forwarded;
    /// <summary>Cumulative retries returned to staging; one message can be counted repeatedly.</summary>
    public ulong BackpressureRequeued;
    /// <summary>Cumulative successful staging admissions for each named scheduling class.</summary>
    public GamePriorityCounters AdmittedByPriority;
    /// <summary>Cumulative transport admissions for each named scheduling class.</summary>
    public GamePriorityCounters ForwardedByPriority;
    /// <summary>Cumulative successful-forward delay samples; admission to transport, not delivery.</summary>
    public ulong QueueDelaySamples;
    /// <summary>Estimated cumulative local queue-delay P90 in microseconds.</summary>
    public ulong QueueDelayP90Us;
    /// <summary>Estimated cumulative local queue-delay P95 in microseconds.</summary>
    public ulong QueueDelayP95Us;
    /// <summary>Estimated cumulative local queue-delay P99 in microseconds.</summary>
    public ulong QueueDelayP99Us;
    /// <summary>Largest sampled local queue delay in microseconds.</summary>
    public ulong QueueDelayMaxUs;
    /// <summary>Same delay sample count, restricted to messages carrying a tick.</summary>
    public ulong TickQueueDelaySamples;
    /// <summary>Tick-bearing messages' estimated cumulative queue-delay P90, microseconds.</summary>
    public ulong TickQueueDelayP90Us;
    /// <summary>Tick-bearing messages' estimated cumulative queue-delay P95, microseconds.</summary>
    public ulong TickQueueDelayP95Us;
    /// <summary>Tick-bearing messages' estimated cumulative queue-delay P99, microseconds.</summary>
    public ulong TickQueueDelayP99Us;
    /// <summary>Largest sampled tick-bearing message queue delay, microseconds.</summary>
    public ulong TickQueueDelayMaxUs;
}

/// <summary>Runtime-wide early-data buffering during business-version negotiation, including ready data awaiting Poll.
/// Byte gauges count payload only, not framing or allocated memory.</summary>
[StructLayout(LayoutKind.Sequential)]
public struct GameRangeBuffer {
    internal uint Size, Abi;
    /// <summary>Current early messages retained, including ready-but-not-yet-polled messages.</summary>
    public ulong BufferedMessages;
    /// <summary>Current early payload bytes; excludes framing/allocator overhead.</summary>
    public ulong BufferedBytes;
    /// <summary>Highest retained early-message count observed.</summary>
    public ulong PeakBufferedMessages;
    /// <summary>Highest retained early payload bytes observed.</summary>
    public ulong PeakBufferedBytes;
    /// <summary>Runtime-wide cap inherited from configured event queue capacity.</summary>
    public ulong MaxBufferedMessages;
    /// <summary>Runtime-wide cap inherited from configured event-byte budget.</summary>
    public ulong MaxBufferedBytes;
    /// <summary>Cumulative per-session early-data budget rejections.</summary>
    public ulong SessionAdmissionRejected;
    /// <summary>Cumulative runtime-wide early-data budget rejections.</summary>
    public ulong RuntimeAdmissionRejected;
}

/// <summary>Runtime-wide cumulative TCP/KCP pending-slot statistics; UDP uses ordinary forwarding.
/// Worker pickup ends replacement eligibility and does not establish peer delivery. Fields are sampled independently.</summary>
[StructLayout(LayoutKind.Sequential)]
public struct GameTransportLatest {
    internal uint Size, Abi;
    /// <summary>Cumulative TCP/KCP pending values replaced before I/O worker pickup.</summary>
    public ulong PendingReplaced;
    /// <summary>Cumulative slots consumed by I/O workers; no recall is possible after pickup.</summary>
    public ulong WorkerPickups;
    /// <summary>Cumulative bounded transport-capacity rejections, including retries.</summary>
    public ulong AdmissionWouldBlock;
    /// <summary>Cumulative admissions referencing retired/unknown sessions.</summary>
    public ulong AdmissionInvalidHandle;
    /// <summary>Cumulative admissions when runtime/session was not accepting work.</summary>
    public ulong AdmissionInvalidState;
    /// <summary>Cumulative admissions before transport readiness.</summary>
    public ulong AdmissionHandshakeRequired;
    /// <summary>Cumulative unsupported-path rejections; UDP uses ordinary forwarding.</summary>
    public ulong AdmissionNotSupported;
    /// <summary>Cumulative size-limit rejections.</summary>
    public ulong AdmissionMessageTooLarge;
    /// <summary>Cumulative admission failures outside the explicit categories.</summary>
    public ulong AdmissionOtherFailures;
}

internal static unsafe partial class Native {
    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    internal static extern int rnet_game_scheduled_queue_snapshot(ulong runtime, GameScheduledQueue* snapshot);
    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    internal static extern int rnet_game_range_buffer_snapshot(ulong runtime, GameRangeBuffer* snapshot);
    [DllImport(Library, CallingConvention = CallingConvention.Cdecl)]
    internal static extern int rnet_game_transport_latest_snapshot(ulong runtime, GameTransportLatest* snapshot);
}

public sealed unsafe partial class GameRuntime {
    /// <summary>Copies priority queue gauges, cumulative outcomes and local queue-delay samples.</summary>
    /// <returns>An owned value; querying does not advance sends/timers or reset counters.</returns>
    /// <exception cref="ObjectDisposedException">The runtime has been disposed or successfully closed.</exception>
    /// <exception cref="RNetException">The runtime is closing or the native query fails.</exception>
    public GameScheduledQueue ScheduledQueueSnapshot() {
        using var h = Lease(); GameScheduledQueue snapshot = default;
        Native.Check(Native.rnet_game_scheduled_queue_snapshot(h.Value, &snapshot)); return snapshot;
    }
    /// <summary>Copies early-data usage, limits, peaks and rejection counters for version negotiation.</summary>
    /// <returns>An owned value; querying does not advance sends/timers or reset counters.</returns>
    /// <exception cref="ObjectDisposedException">The runtime has been disposed or successfully closed.</exception>
    /// <exception cref="RNetException">The runtime is closing or the native query fails.</exception>
    public GameRangeBuffer RangeBufferSnapshot() {
        using var h = Lease(); GameRangeBuffer snapshot = default;
        Native.Check(Native.rnet_game_range_buffer_snapshot(h.Value, &snapshot)); return snapshot;
    }
    /// <summary>Copies transport pending-slot replacement, worker pickup and admission-failure counters.</summary>
    /// <returns>An owned value; querying does not advance sends/timers or reset counters.</returns>
    /// <exception cref="ObjectDisposedException">The runtime has been disposed or successfully closed.</exception>
    /// <exception cref="RNetException">The runtime is closing or the native query fails.</exception>
    public GameTransportLatest TransportLatestSnapshot() {
        using var h = Lease(); GameTransportLatest snapshot = default;
        Native.Check(Native.rnet_game_transport_latest_snapshot(h.Value, &snapshot)); return snapshot;
    }
}
