using RNet;
internal static class OptionsTests {
    internal static void Run() {
        foreach (var (profile, expected) in new[] { (GameProfile.Realtime, Transport.Udp),
            (GameProfile.ReliableRealtime, Transport.Kcp), (GameProfile.Session, Transport.Tcp) }) {
            var defaults = GameProfiles.Defaults(profile);
            if (defaults.Transport != expected || !defaults.InitialEncryption) throw new Exception("profile differs from native defaults");
        }
        try { GameProfiles.Defaults((GameProfile)99); throw new Exception("unknown profile accepted"); }
        catch (RNetException error) when (error.Code == -1) { }
        foreach (var options in new[] { new GameOptions { HandshakeRatePerIp = 0 },
            new GameOptions { HandshakeBurstPerIp = 0 }, new GameOptions { Ipv6AdmissionPrefixBits = 129 },
            new GameOptions { ResumeTicketTtlMs = 300001 },
            new GameOptions { QualityPolicy = new GameQualityPolicy { MinimumRTTSamples = 0 } },
            new GameOptions { QualityPolicy = new GameQualityPolicy { MinimumUDPPackets = 65 } },
            new GameOptions { QualityPolicy = new GameQualityPolicy { FairKCPRetransmissionPerMille = 1001 } } }) {
            try { using var invalid = new GameRuntime(options); throw new Exception("invalid IP policy was not forwarded"); }
            catch (RNetException error) when (error.Code == -1) { }
        }
        using var valid = new GameRuntime(new GameOptions { HandshakeRatePerIp = 5, HandshakeBurstPerIp = 7, Ipv6AdmissionPrefixBits = 64 });
        Console.WriteLine("PASS profiles and IP admission settings");
    }
}
