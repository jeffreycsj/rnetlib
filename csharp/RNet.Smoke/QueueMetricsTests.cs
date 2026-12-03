using System.Diagnostics;
using System.Runtime.InteropServices;
using RNet;

internal static class QueueMetricsTests {
    private static void Require(bool value, string message) {
        if (!value) throw new Exception(message);
    }
    private static void Pump(GameRuntime server, GameRuntime client, Func<bool> done,
        Action<GameEvent>? onServer = null, Action<GameEvent>? onClient = null) {
        var deadline = Stopwatch.StartNew();
        while (!done() && deadline.Elapsed < TimeSpan.FromSeconds(10)) {
            foreach (var e in server.Poll(64, 1)) onServer?.Invoke(e);
            foreach (var e in client.Poll(64, 1)) onClient?.Invoke(e);
        }
        Require(done(), "queue telemetry event deadline exceeded");
    }
    private static void Counts(GamePriorityCounters counts, string label) {
        Require(counts.Low == 1 && counts.Normal == 2 && counts.High == 3 && counts.Critical == 4, label);
    }
    internal static void Run() {
        Require(Marshal.SizeOf<GameScheduledQueue>() == 216 && Marshal.SizeOf<GamePriorityCounters>() == 32 &&
            Marshal.SizeOf<GameRangeBuffer>() == 72 && Marshal.SizeOf<GameTransportLatest>() == 80, "queue ABI sizes");
        foreach (var transport in new[] { Transport.Tcp, Transport.Udp, Transport.Kcp }) Run(transport);
        foreach (bool checkedClose in new[] { false, true }) {
            using var runtime = new GameRuntime();
            runtime.Stop();
            _ = runtime.ScheduledQueueSnapshot(); _ = runtime.RangeBufferSnapshot(); _ = runtime.TransportLatestSnapshot();
            if (checkedClose) runtime.Close(); else runtime.Dispose();
            foreach (Action query in new Action[] { () => runtime.ScheduledQueueSnapshot(),
                () => runtime.RangeBufferSnapshot(), () => runtime.TransportLatestSnapshot() }) {
                try { query(); throw new Exception("closed runtime accepted queue query"); }
                catch (ObjectDisposedException) { }
            }
        }
        Console.WriteLine("PASS queue telemetry: stopped queries and closed/disposed rejection");
    }
    private static void Run(Transport transport) {
        const uint eventCapacity = 257;
        const ulong eventBytes = 8 * 1024 * 1024 + 123;
        using var serverKey = Keypair.Generate();
        using var clientKey = Keypair.Generate();
        using var server = new GameRuntime(new GameOptions {
            ScheduledMaxMessages = 10, EventQueueCapacity = eventCapacity, MaxEventBytes = eventBytes
        });
        using var client = new GameRuntime(null, clientKey, serverKey.PublicKey);
        var range = server.RangeBufferSnapshot();
        Require(range.MaxBufferedMessages == eventCapacity && range.MaxBufferedBytes == eventBytes &&
            range.BufferedMessages == 0 && range.BufferedBytes == 0 && range.PeakBufferedMessages == 0 &&
            range.PeakBufferedBytes == 0 && range.SessionAdmissionRejected == 0 &&
            range.RuntimeAdmissionRejected == 0, "initial negotiation buffer and configured limits");
        var initial = server.ScheduledQueueSnapshot();
        Require(initial.QueuedMessages == 0 && initial.QueuedBytes == 0 && initial.QueueDelaySamples == 0 &&
            initial.TickQueueDelaySamples == 0 && initial.QueueDelayP99Us == 0 && initial.TickQueueDelayP99Us == 0,
            "empty scheduler has no measured delay");
        var endpoint = server.Listen(new ServerOptions(serverKey) { Transport = transport });
        client.Connect(new ClientOptions { Transport = transport, Port = server.LocalPort(endpoint) });
        ulong session = 0; bool clientReady = false;
        Pump(server, client, () => session != 0 && clientReady, e => {
            if (e.Type == GameEventType.AuthRequest) server.AuthDecide(e.Session, true);
            if (e.Type == GameEventType.SessionReady) session = e.Session;
        }, e => { if (e.Type == GameEventType.SessionReady) clientReady = true; });
        for (uint priority = 1; priority <= 4; priority++) {
            for (uint n = 0; n < priority; n++) server.Send(session, new[] { (byte)priority },
                new GameSendOptions { Priority = (GamePriority)priority, Tick = priority % 2 == 0 ? 0u : null });
        }
        var staged = server.ScheduledQueueSnapshot();
        Require(staged.QueuedMessages == 10 && staged.QueuedBytes > 10 && staged.Forwarded == 0, "sends stay staged until poll");
        Counts(staged.AdmittedByPriority, "admitted priority order");
        try { server.Send(session, Array.Empty<byte>()); throw new Exception("full scheduler accepted message"); }
        catch (RNetException e) { Require(e.Code == -4, "budget rejection must be WouldBlock"); }
        Require(server.ScheduledQueueSnapshot().AdmissionRejected == 1 &&
            server.ScheduledQueueSnapshot().QueuedMessages == 10, "rejected send preserves admitted work");
        int received = 0;
        Pump(server, client, () => received == 10, null, e => {
            if (e.Type == GameEventType.Message) {
                Require(e.Data.Length == 1 && e.Data[0] >= 1 && e.Data[0] <= 4, "scheduled payload");
                received++;
            }
        });
        var forwarded = server.ScheduledQueueSnapshot();
        Require(forwarded.QueuedMessages == 0 && forwarded.QueuedBytes == 0 && forwarded.Forwarded == 10 &&
            forwarded.QueueDelaySamples == 10 && forwarded.TickQueueDelaySamples == 6 &&
            forwarded.SendFailed == 0 && forwarded.ClosedDropped == 0, "forwarding and tick delay samples");
        Counts(forwarded.ForwardedByPriority, "forwarded priority order");
        Require(forwarded.QueueDelayP90Us <= forwarded.QueueDelayP95Us &&
            forwarded.QueueDelayP95Us <= forwarded.QueueDelayP99Us &&
            forwarded.TickQueueDelayP90Us <= forwarded.TickQueueDelayP95Us &&
            forwarded.TickQueueDelayP95Us <= forwarded.TickQueueDelayP99Us, "ordered histogram percentiles");
        // The existing text exporter independently maps native histograms; compare the ABI tail too.
        var text = server.PrometheusSnapshot();
        foreach (var (metric, value) in new[] {
            ("queue_delay_seconds{quantile=\"0.9\"}", forwarded.QueueDelayP90Us),
            ("queue_delay_seconds{quantile=\"0.95\"}", forwarded.QueueDelayP95Us),
            ("queue_delay_seconds{quantile=\"0.99\"}", forwarded.QueueDelayP99Us),
            ("queue_delay_max_seconds", forwarded.QueueDelayMaxUs),
            ("tick_queue_delay_seconds{quantile=\"0.9\"}", forwarded.TickQueueDelayP90Us),
            ("tick_queue_delay_seconds{quantile=\"0.95\"}", forwarded.TickQueueDelayP95Us),
            ("tick_queue_delay_seconds{quantile=\"0.99\"}", forwarded.TickQueueDelayP99Us),
            ("tick_queue_delay_max_seconds", forwarded.TickQueueDelayMaxUs)
        }) {
            var prefix = $"rnet_game_scheduled_{metric} ";
            var sample = text.Split('\n').Single(line => line.StartsWith(prefix, StringComparison.Ordinal));
            var seconds = double.Parse(sample[prefix.Length..], System.Globalization.CultureInfo.InvariantCulture);
            Require(Math.Abs(seconds * 1_000_000.0 - value) < 0.001, "typed/text histogram agreement");
        }
        Require(staged.QueuedMessages == 10 && staged.Forwarded == 0, "owned snapshot remains unchanged");
        server.Send(session, Array.Empty<byte>(), new GameSendOptions { ExpiryMs = 1 });
        Thread.Sleep(20);
        Require(server.ScheduledQueueSnapshot().QueuedMessages == 1, "query does not expire staged work");
        server.Poll();
        var expired = server.ScheduledQueueSnapshot();
        Require(expired.ExpiredDropped == 1 && expired.QueuedMessages == 0 && expired.QueuedBytes == 0 &&
            expired.Forwarded == 10 && expired.QueueDelaySamples == 10, "expiry is not forwarding or a delay sample");
        for (byte n = 0; n < 3; n++) {
            server.SendLatest(session, 7, new[] { n });
            Require(server.FlushRealtime(1) == 1, "latest forwarded to transport");
            bool delivered = false;
            Pump(server, client, () => delivered, null, e => {
                if (e.Type == GameEventType.Message) {
                    Require(e.Data.SequenceEqual(new[] { n }), "latest payload and no expired delivery"); delivered = true;
                }
            });
        }
        var latest = server.TransportLatestSnapshot();
        Require(latest.WorkerPickups == (transport == Transport.Udp ? 0ul : 3ul) && latest.PendingReplaced == 0 &&
            latest.AdmissionWouldBlock == 0 && latest.AdmissionInvalidHandle == 0 && latest.AdmissionInvalidState == 0 &&
            latest.AdmissionHandshakeRequired == 0 && latest.AdmissionNotSupported == 0 &&
            latest.AdmissionMessageTooLarge == 0 && latest.AdmissionOtherFailures == 0, "transport pickup accounting and UDP boundary");
        server.Send(session, Array.Empty<byte>());
        server.CloseSession(session);
        var closed = server.ScheduledQueueSnapshot();
        Require(closed.ClosedDropped == 1 && closed.QueuedMessages == 0 && closed.QueuedBytes == 0 &&
            closed.AdmissionRejected == 1 && closed.ExpiredDropped == 1, "close discards queue without resetting counters");
        Console.WriteLine($"PASS {transport} queue telemetry: priority, budgets, delay, expiry, pickup, close");
    }
}
