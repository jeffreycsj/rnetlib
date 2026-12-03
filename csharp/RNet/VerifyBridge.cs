using System.Runtime.InteropServices;

namespace RNet;

internal static unsafe class VerifyBridge {
    [ThreadStatic] internal static bool InCallback;
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
    internal delegate uint Callback(nint user, byte* key, nuint length);
    internal static readonly Callback Function = Invoke;
    private static uint Invoke(nint user, byte* key, nuint length) {
        LogState? state = null;
        bool previous = InCallback;
        InCallback = true;
        try {
            if (user == 0 || key == null || length != 32) return 0;
            state = (LogState)GCHandle.FromIntPtr(user).Target!;
            // Copy public identity bytes so user code cannot retain native memory.
            return state.Verifier!(new ReadOnlySpan<byte>(key, 32).ToArray()) ? 1u : 0u;
        } catch (Exception) {
            if (state != null) Interlocked.Increment(ref state.VerifierExceptions);
            return 0; // Managed exceptions must never escape a reverse P/Invoke.
        } finally { InCallback = previous; }
    }
}
