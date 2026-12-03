using System.Diagnostics;
using RNet;

internal static class VerifierTests {
    internal static void Run() {
        ConcurrentClose();
        foreach (var transport in new[] { Transport.Tcp, Transport.Udp, Transport.Kcp }) {
            foreach (var mode in new[] { "accept", "reject", "throw" }) {
                using var serverKey = Keypair.Generate(); using var clientKey = Keypair.Generate();
                int calls = 0, guarded = 0; GameRuntime? active = null;
                using var runtime = new GameRuntime(new GameOptions { ScheduledMaxMessages = 1, ResumeTicketTtlMs = 1000, MaxResumeTickets = 1, QualityPolicy = new GameQualityPolicy { MinimumRTTSamples = 1 } }, clientKey: clientKey, verifyServer: key => {
                    Interlocked.Increment(ref calls);
                    if (!key.SequenceEqual(serverKey.PublicKey)) return false;
                    try { active!.Stop(); } catch (InvalidOperationException) { Interlocked.Increment(ref guarded); }
                    if (mode == "throw") throw new Exception("verification failed");
                    return mode == "accept";
                });
                active = runtime;
                var listener = runtime.Listen(new ServerOptions(serverKey) { Transport = transport, ProtocolId = 73, MinVersion = 1, MaxVersion = 1 });
                runtime.Connect(new ClientOptions { BindHost = "127.0.0.1", Transport = transport, Port = runtime.LocalPort(listener), ProtocolId = 73, MinVersion = 1, MaxVersion = 1 });
                GC.Collect(); GC.WaitForPendingFinalizers();
                ulong readySession = 0; int ready = 0; bool failed = false, auth = false;
                var time = Stopwatch.StartNew();
                while (ready != 2 && !failed && time.Elapsed < TimeSpan.FromSeconds(5)) {
                    foreach (var e in runtime.Poll(32, 5)) {
                        if (e.Type == GameEventType.AuthRequest) { auth = true; runtime.AuthDecide(e.Session, true); }
                        if (e.Type == GameEventType.SessionReady) { ready++; readySession = e.Session; }
                        if (e.Type == GameEventType.JoinFailed) failed = true;
                    }
                }
                if (calls != 1 || guarded != 1) throw new Exception("verifier lifecycle guard failed");
                if (!(mode == "accept" ? ready == 2 && !failed : failed && !auth && ready == 0)) throw new Exception("verifier trust decision failed");
                if (runtime.VerifierExceptions != (mode == "throw" ? 1 : 0)) throw new Exception("verifier exceptions not recorded");
                if (mode == "accept") {
                    runtime.Send(readySession, new byte[] { 0, 255 });
                    bool blocked = false;
                    try { runtime.Send(readySession, new byte[] { 1 }); }
                    catch (RNetException error) { blocked = error.Code == -4; }
                    if (!blocked) throw new Exception("full queue did not return WouldBlock");
                    if (runtime.FlushScheduled(0) != 0 || runtime.FlushScheduled(1) != 1) throw new Exception("explicit flush failed");
                    int writable = 0; var recovery = Stopwatch.StartNew();
                    while (writable == 0 && recovery.Elapsed < TimeSpan.FromSeconds(3)) {
                        foreach (var e in runtime.Poll(1, 5)) {
                            if (e.Type == GameEventType.Writable) {
                                if (e.Session != readySession) throw new Exception("wrong writable session");
                                writable++;
                            }
                        }
                    }
                    if (writable != 1) throw new Exception("game queue recovery was not observable in C#");
                    runtime.Send(readySession, new byte[] { 1 });
                    var before = runtime.LatencyMetrics(); var window = runtime.LatencyMetrics(true); var after = runtime.LatencyMetrics();
                    if (before.Length != 8 || window.Length != 8 || after.Length != 8 || before[1].SampleCount == 0 || after[1].SampleCount < before[1].SampleCount)
                        throw new Exception("latency ABI/window accounting failed");
                }
                runtime.Close();
            }
        }
    }
    private static void ConcurrentClose() {
        using var serverKey = Keypair.Generate(); using var clientKey = Keypair.Generate();
        using var entered = new CountdownEvent(2); using var release = new ManualResetEventSlim();
        GameRuntime? active = null;
        using var runtime = new GameRuntime(new GameOptions { WorkerThreads = 4 }, clientKey, verifyServer: key => {
            entered.Signal();
            if (!release.Wait(TimeSpan.FromSeconds(5))) throw new Exception("test verifier release timeout");
            try { _ = active!.PrometheusSnapshot(); } catch (RNetException) { }
            return key.SequenceEqual(serverKey.PublicKey);
        });
        active = runtime;
        var listener = runtime.Listen(new ServerOptions(serverKey) { ProtocolId = 73, MinVersion = 1, MaxVersion = 1 });
        Task? closing = null;
        try {
            for (int i = 0; i < 2; i++) runtime.Connect(new ClientOptions { Port = runtime.LocalPort(listener), ProtocolId = 73, MinVersion = 1, MaxVersion = 1 });
            if (!entered.Wait(TimeSpan.FromSeconds(3))) throw new Exception("verifiers did not run concurrently");
            closing = Task.Run(() => runtime.Close());
            if (closing.Wait(30)) throw new Exception("close freed a live verifier");
            GC.Collect(); GC.WaitForPendingFinalizers();
            release.Set();
            if (!closing.Wait(TimeSpan.FromSeconds(3))) throw new Exception("close deadlocked with verifier query");
        } finally { release.Set(); closing?.Wait(TimeSpan.FromSeconds(5)); }
        Console.WriteLine("PASS custom verifier: concurrent callbacks and checked Close retain callback context");
    }

}
