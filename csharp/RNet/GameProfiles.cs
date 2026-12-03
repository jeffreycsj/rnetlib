namespace RNet;

/// <summary>Local endpoint defaults; profile is never sent per message or negotiated with peers.</summary>
public enum GameProfile : uint {
    /// <summary>Encrypted UDP for application-managed loss tolerance.</summary>
    Realtime = 1,
    /// <summary>Encrypted KCP for reliable real-time messages.</summary>
    ReliableRealtime = 2,
    /// <summary>Encrypted TCP for ordered sessions.</summary>
    Session = 3
}

/// <summary>Expands native profile defaults without creating a runtime or weakening peer trust.</summary>
public static class GameProfiles {
    /// <summary>Returns the fixed transport and initial server encryption policy.</summary>
    /// <param name="profile">Known scenario; unknown numeric values throw RNetException.</param>
    /// <returns>Values to copy into server/client options; addresses, identities and protocols remain caller-owned.</returns>
    public static (Transport Transport, bool InitialEncryption) Defaults(GameProfile profile) {
        Native.CheckAbi();
        Native.Check(Native.rnet_game_profile_defaults((uint)profile, out var transport, out var encrypted));
        return ((Transport)transport, encrypted != 0);
    }
}
