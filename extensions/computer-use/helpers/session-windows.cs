// Shared by the desktop worker and the indicator. Never switch desktops or
// select another user's console: an active RDP session can be valid too.
public static class SessionGuard {
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] static extern IntPtr GetThreadDesktop(uint thread);
    [DllImport("user32.dll", EntryPoint="GetUserObjectInformationW", ExactSpelling=true)]
    static extern bool GetInfo(IntPtr obj, int index, out int value, int size, out int needed);
    [DllImport("user32.dll", EntryPoint="GetUserObjectInformationW", CharSet=CharSet.Unicode, ExactSpelling=true)]
    static extern bool GetName(IntPtr obj, int index, System.Text.StringBuilder value, int size, out int needed);
    [DllImport("wtsapi32.dll", ExactSpelling=true)]
    static extern bool WTSQuerySessionInformationW(IntPtr server, int session, int info, out IntPtr data, out int size);
    [DllImport("wtsapi32.dll")] static extern void WTSFreeMemory(IntPtr data);

    // Prefix of WTSINFOEXW: the level-1 union is 8-byte aligned (LARGE_INTEGER).
    [StructLayout(LayoutKind.Explicit, Size=20)]
    struct SessionInfo {
        [FieldOffset(0)] public int level;
        [FieldOffset(8)] public int id;
        [FieldOffset(12)] public int state;
        [FieldOffset(16)] public int flags;
    }
    static readonly int session = System.Diagnostics.Process.GetCurrentProcess().SessionId;
    static long nextCheck;
    static void Require(bool ok, string reason) {
        if (!ok) throw new InvalidOperationException("Windows desktop unavailable: " + reason);
    }
    public static int Begin(int expected) {
        Require(session > 0 && Environment.UserInteractive, "run in the logged-in user's interactive session, not Session 0.");
        Require(expected == 0 || expected == session, "Windows session changed. Reconnect to the original desktop.");
        int needed;
        var name = new System.Text.StringBuilder(64);
        Require(GetName(GetThreadDesktop(GetCurrentThreadId()), 2, name, name.Capacity * 2, out needed) &&
            String.Equals(name.ToString(), "Default", StringComparison.OrdinalIgnoreCase), "expected the user's Default desktop.");
        nextCheck = 0;
        Check();
        return session;
    }
    public static void Check() {
        // UOI_IO checks this thread's own desktop, even when another readable
        // desktop becomes active. Never close the borrowed thread handle.
        int input, needed;
        Require(GetInfo(GetThreadDesktop(GetCurrentThreadId()), 6, out input, 4, out needed) && input != 0,
            "desktop switched, locked or secure. Return to the unlocked desktop.");
        long now = System.Diagnostics.Stopwatch.GetTimestamp();
        if (now < nextCheck) return;
        IntPtr data;
        int size;
        Require(WTSQuerySessionInformationW(IntPtr.Zero, session, 25, out data, out size), "cannot verify Windows session state.");
        try {
            Require(data != IntPtr.Zero && size >= Marshal.SizeOf(typeof(SessionInfo)), "missing Windows session state.");
            SessionInfo info = (SessionInfo)Marshal.PtrToStructure(data, typeof(SessionInfo));
            Require(info.level == 1 && info.id == session && info.state == 0, "session is disconnected or inactive.");
            // WTS_SESSIONSTATE_UNLOCK on supported Windows 10+ systems.
            Require(info.flags == 1, "session is locked or unlock state is unknown.");
            nextCheck = now + System.Diagnostics.Stopwatch.Frequency / 10;
        } finally { WTSFreeMemory(data); }
    }
}
