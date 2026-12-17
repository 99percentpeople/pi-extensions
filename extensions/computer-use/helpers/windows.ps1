$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
[Console]::OutputEncoding = New-Object Text.UTF8Encoding($false)
$r = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('__REQUEST__')) | ConvertFrom-Json
if (![Environment]::UserInteractive -or [Diagnostics.Process]::GetCurrentProcess().SessionId -eq 0) {
    throw "No interactive Windows desktop in this session (Session $([Diagnostics.Process]::GetCurrentProcess().SessionId)). Run Computer Use in the logged-in user's session. Shell and file access are separate."
}
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
using System.Collections.Generic;
using System.Threading;
// __SESSION_GUARD__

// Out-of-context WinEvents require a message loop on the registering thread.
// Only signal a resample here: no PowerShell, UIA or window inspection inside
// callbacks, and no unbounded queue of desktop events or captured input.
public sealed class DesktopEvents : IDisposable {
    delegate void Callback(IntPtr hook, uint kind, IntPtr hwnd, int obj, int child, uint thread, uint time);
    [DllImport("user32.dll")] static extern IntPtr SetWinEventHook(uint first, uint last, IntPtr module, Callback cb, uint pid, uint tid, uint flags);
    [DllImport("user32.dll")] static extern bool UnhookWinEvent(IntPtr hook);
    [DllImport("user32.dll")] static extern uint MsgWaitForMultipleObjects(uint count, IntPtr[] handles, bool all, uint ms, uint mask);
    [DllImport("user32.dll")] static extern bool PeekMessage(out Message msg, IntPtr hwnd, uint min, uint max, uint remove);
    [StructLayout(LayoutKind.Sequential)]
    struct Message { public IntPtr hwnd; public uint id; public UIntPtr w; public IntPtr l; public uint time; public int x, y; public uint reserved; }
    readonly ManualResetEvent stop = new ManualResetEvent(false);
    readonly AutoResetEvent wake = new AutoResetEvent(false);
    readonly Thread thread;
    readonly Callback callback;
    readonly bool focus;
    volatile string failure;
    public DesktopEvents(bool watchFocus) {
        focus = watchFocus;
        callback = Notify;
        thread = new Thread(Run) { IsBackground = true };
        thread.Start();
        try { if (!Wait(2000)) throw new Exception("Windows event listener startup timed out"); }
        catch { Dispose(); throw; }
    }
    void Notify(IntPtr hook, uint kind, IntPtr hwnd, int obj, int child, uint tid, uint time) {
        if (kind < 0x8000 || kind == 0x8005 || (obj == 0 && child == 0)) wake.Set();
    }
    void Run() {
        var hooks = new List<IntPtr>();
        try {
            // WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS
            hooks.Add(SetWinEventHook(3, 3, IntPtr.Zero, callback, 0, 0, 2)); // foreground
            if (focus) hooks.Add(SetWinEventHook(0x8005, 0x8005, IntPtr.Zero, callback, 0, 0, 2));
            else {
                hooks.Add(SetWinEventHook(16, 17, IntPtr.Zero, callback, 0, 0, 2)); // minimize
                hooks.Add(SetWinEventHook(0x8000, 0x8003, IntPtr.Zero, callback, 0, 0, 2)); // create/destroy/show/hide
                hooks.Add(SetWinEventHook(0x800C, 0x800C, IntPtr.Zero, callback, 0, 0, 2)); // title
            }
            if (hooks.Contains(IntPtr.Zero)) throw new Exception("Cannot subscribe to Windows events");
            var handles = new IntPtr[] { stop.SafeWaitHandle.DangerousGetHandle() };
            wake.Set();
            while (true) {
                uint result = MsgWaitForMultipleObjects(1, handles, false, 0xffffffff, 0x04ff); // QS_ALLINPUT
                if (result == 0) break;
                if (result != 1) throw new Exception("Windows event listener stopped");
                Message msg;
                while (!stop.WaitOne(0) && PeekMessage(out msg, IntPtr.Zero, 0, 0, 1)) {}
            }
        } catch (Exception ex) { failure = ex.Message; wake.Set(); }
        finally { foreach (var h in hooks) if (h != IntPtr.Zero) UnhookWinEvent(h); }
    }
    public bool Wait(int ms) {
        bool fired = wake.WaitOne(ms);
        if (failure != null) throw new Exception(failure);
        return fired;
    }
    public void Dispose() {
        stop.Set();
        thread.Join(); // unhook on the registering thread before releasing handles
        stop.Dispose(); wake.Dispose();
    }
}
// UIA callbacks arrive on provider threads without a PowerShell runspace.
// Never read callback payloads: only wake the bounded, guarded tree query.
public sealed class UiaEvents : IDisposable {
    readonly AutoResetEvent wake = new AutoResetEvent(false);
    public void Notify(object sender, EventArgs args) {
        try { wake.Set(); } catch (ObjectDisposedException) {} // late callback
    }
    public bool Wait(int ms) { return wake.WaitOne(ms); }
    public void Dispose() { wake.Dispose(); }
}
public static class DesktopNative {
    public struct RECT { public int left, top, right, bottom; }
    public struct POINT { public int x, y; }
    delegate bool Callback(IntPtr h, IntPtr arg);
    [DllImport("user32.dll")] static extern bool EnumWindows(Callback callback, IntPtr arg);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder title, int count);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT rect);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr value);
    [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT point);
    [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(POINT point);
    [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr window, uint flag);
    [DllImport("user32.dll")] static extern int GetSystemMetrics(int index);

    public static void Target(int x, int y, string expected) {
        POINT actual;
        if (!GetCursorPos(out actual) || actual.x != x || actual.y != y)
            throw new Exception("System pointer could not reach target");
        CheckPoint(x, y, expected);
    }
    public static void CheckPoint(int x, int y, string expected) {
        if (!String.IsNullOrEmpty(expected)) {
            IntPtr root = GetAncestor(WindowFromPoint(new POINT { x=x, y=y }), 2);
            if (root == IntPtr.Zero || root.ToInt64().ToString() != expected)
                throw new Exception("Target window is covered. Observe again.");
        }
    }
    // Bind a snapshot to both its provider identity and the visible action.
    // Frame each field so control names cannot collide with adjacent fields.
    public static string ElementRef(string[] fields) {
        var text = new StringBuilder();
        foreach (var s in fields) text.Append(s == null ? -1 : s.Length).Append(':').Append(s);
        using (var hash = System.Security.Cryptography.SHA256.Create()) {
            byte[] bytes = hash.ComputeHash(Encoding.Unicode.GetBytes(text.ToString()));
            return "uia:" + BitConverter.ToString(bytes, 0, 12).Replace("-", "").ToLowerInvariant();
        }
    }
    // Normalize to the centre of a pixel across the full virtual desktop,
    // including monitors to the left of or above the primary display.
    static int Absolute(int value, int origin, int size) {
        return (int)(((long)(value - origin) * 65536 + 32768) / size);
    }
    static Input Motion(int x, int y) {
        var move = new Input();
        move.data.mouse = new Mouse {
            x = Absolute(x, GetSystemMetrics(76), GetSystemMetrics(78)),
            y = Absolute(y, GetSystemMetrics(77), GetSystemMetrics(79)),
            flags = 0xC001 // ABSOLUTE | VIRTUALDESK | MOVE
        };
        return move;
    }
    // Send the approach as well as the stroke through the input queue. Warping
    // to the start with SetCursorPos can lose the first drag in Windows Paint
    // after a toolbar click, even when GetCursorPos reports the right point.
    public static void Move(int x, int y) {
        var move = Motion(x, y);
        move.data.mouse.flags |= 0x2000; // MOUSEEVENTF_MOVE_NOCOALESCE
        if (SendInput(1, new Input[] { move }, Marshal.SizeOf(typeof(Input))) != 1)
            throw new Exception("System pointer motion incomplete");
    }
    public static void Pointer(int x, int y, uint flags, int wheel, uint release) {
        var move = Motion(x, y);
        var button = new Input();
        button.data.mouse = new Mouse { flags = flags, data = wheel };
        var up = new Input();
        up.data.mouse.flags = release;
        // Send the final position and press together, so physical motion
        // cannot put an unrelated window under the click between events.
        Input[] events = release != 0 ? new Input[] { move, button, up } : new Input[] { move, button };
        uint sent = SendInput((uint)events.Length, events, Marshal.SizeOf(typeof(Input)));
        if (sent != events.Length) {
            if (sent == 2 && release != 0) Release(release);
            throw new Exception("System mouse input incomplete. Check target and permissions.");
        }
    }
    public static void Release(uint flags) {
        var up = new Input();
        up.data.mouse.flags = flags;
        if (SendInput(1, new Input[] { up }, Marshal.SizeOf(typeof(Input))) != 1)
            throw new Exception("Cannot release mouse button");
    }
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern bool GetGUIThreadInfo(uint thread, ref GuiInfo info);
    [DllImport("user32.dll")] static extern short GetAsyncKeyState(int key);
    [DllImport("user32.dll")] static extern uint SendInput(uint count, Input[] events, int size);
    public struct GuiInfo {
        public int size, flags;
        public IntPtr active, focus, capture, menuOwner, moveSize, caret;
        public RECT rect;
    }
    public static long[] KeyboardTarget() {
        GuiInfo info = new GuiInfo { size = Marshal.SizeOf(typeof(GuiInfo)) };
        if (!GetGUIThreadInfo(0, ref info) || info.active == IntPtr.Zero || info.focus == IntPtr.Zero ||
            info.active != GetForegroundWindow()) throw new Exception("No stable foreground keyboard target");
        return new long[] { info.active.ToInt64(), info.focus.ToInt64() };
    }
    // INPUT shares an aligned union between keyboard and pointer events.
    public struct Mouse { public int x,y,data; public uint flags,time; public UIntPtr extra; }
    public struct Keyboard { public ushort vk, scan; public uint flags, time; public UIntPtr extra; }
    [StructLayout(LayoutKind.Explicit)]
    public struct Data {
        [FieldOffset(0)] public Mouse mouse;
        [FieldOffset(0)] public Keyboard key;
    }
    public struct Input { public uint type; public Data data; }
    static Input Key(ushort vk, ushort scan, uint flags) {
        var input = new Input { type = 1 };
        input.data.key = new Keyboard { vk = vk, scan = scan, flags = flags };
        return input;
    }
    public static void CheckModifiers() {
        foreach (int vk in new int[] { 16, 17, 18, 91, 92 }) {
            if (GetAsyncKeyState(vk) < 0) throw new Exception("Release held modifiers before input");
        }
    }
    public static void Modifier(int mask, bool down) {
        var events = new List<Input>();
        for (int n = 0; n < 3; ++n) {
            int i = down ? n : 2 - n;
            if ((mask & (1 << i)) != 0) events.Add(Key((ushort)(16 + i), 0, down ? 0u : 2u));
        }
        if (SendInput((uint)events.Count, events.ToArray(), Marshal.SizeOf(typeof(Input))) != events.Count)
            throw new Exception("System modifier input incomplete");
    }
    public static void Send(long active, long focus, string text, ushort[] keys) {
        var events = new List<Input>();
        if (keys != null && keys.Length != 0) {
            foreach (ushort vk in keys) {
                bool extended = (vk >= 33 && vk <= 40) || vk == 46 || vk == 91;
                events.Add(Key(vk, 0, extended ? 1u : 0u));
            }
            for (int i = events.Count - 1; i >= 0; i--) {
                Keyboard k = events[i].data.key;
                events.Add(Key(k.vk, 0, k.flags | 2u));
            }
        } else {
            foreach (char unit in text) {
                events.Add(Key(0, unit, 4)); // KEYEVENTF_UNICODE
                events.Add(Key(0, unit, 6)); // KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
            }
        }
        CheckModifiers();
        long[] current = KeyboardTarget();
        if (active != current[0] || focus != current[1]) throw new Exception("Focus changed. Run focus again.");
        if (SendInput((uint)events.Count, events.ToArray(), Marshal.SizeOf(typeof(Input))) != events.Count)
            throw new Exception("Keyboard input incomplete. Check the target and permissions before retrying.");
    }
    public static object Describe(IntPtr h) {
        RECT rect;
        var title = new StringBuilder(241);
        if (!IsWindowVisible(h) || IsIconic(h) || GetWindowText(h, title, title.Capacity) <= 0 ||
            !GetWindowRect(h, out rect) || rect.right <= rect.left || rect.bottom <= rect.top) return null;
        return new { id=h.ToInt64().ToString(), title=title.ToString(), x=rect.left, y=rect.top,
            width=rect.right-rect.left, height=rect.bottom-rect.top };
    }
    public static List<object> Windows() {
        var result = new List<object>();
        EnumWindows(delegate(IntPtr h, IntPtr arg) {
            object w = Describe(h);
            if (w != null) result.Add(w);
            return result.Count < 150;
        }, IntPtr.Zero);
        return result;
    }
}
'@
if ([DesktopNative]::SetThreadDpiAwarenessContext([IntPtr](-4)) -eq [IntPtr]::Zero) {
    throw "Per-monitor DPI awareness unavailable. Windows 10 1703 or newer required."
}
$serving = $r.action -eq "serve"
$features = $serving -and $r.features
$outputStream = [Console]::OpenStandardOutput()
function Write-Frame([byte[]]$data) {
    if ($serving) {
        $header = [Text.Encoding]::ASCII.GetBytes("PI1 $($data.Length)`n")
        $outputStream.Write($header, 0, $header.Length)
    }
    $outputStream.Write($data, 0, $data.Length)
    $outputStream.Flush()
}
function Invoke-DesktopRequest($r) {
$windowsSessionId = [SessionGuard]::Begin([int]$r.windowsSessionId)

function Read-Cursor {
    $p = New-Object DesktopNative+POINT
    if (![DesktopNative]::GetCursorPos([ref]$p)) { throw "Cannot access the interactive pointer" }
    return @{ x=$p.x; y=$p.y }
}
function Write-Json($value) {
    if ($listener) {
        try { $value.waitFor = Wait-DesktopEvent }
        catch { throw "Input dispatched but event wait failed. Observe before retrying: $($_.Exception.Message)" }
    }
    if (!$r.afterRegion) {
        Assert-Control
        Write-Frame ([Text.Encoding]::UTF8.GetBytes(($value | ConvertTo-Json -Depth 8 -Compress)))
        return
    }
    # Fixed, absolute crops only. Never repeat input if the capture fails.
    try {
        Wait-Until ([Diagnostics.Stopwatch]::StartNew()) $r.afterRegion.settleMs
        $area = $r.afterRegion
        $screens = @([Windows.Forms.Screen]::AllScreens | ForEach-Object { $_.Bounds })
        if ($screens.Count -ne $area.monitors.Count) { throw "Displays changed" }
        foreach ($m in $area.monitors) {
            if (!($screens | Where-Object { $_.X -eq $m.x -and $_.Y -eq $m.y -and $_.Width -eq $m.width -and $_.Height -eq $m.height })) {
                throw "Displays changed"
            }
        }
        $value.cursor = Read-Cursor
        $prefix = [Text.Encoding]::UTF8.GetBytes(($value | ConvertTo-Json -Depth 8 -Compress) + "`n")
        Write-Capture $area $prefix
    } catch { throw "Action completed but capture failed. Observe before retrying: $($_.Exception.Message)" }
}
$listener = $null
$structureHandler = $propertyHandler = $null
$state = $null
$map = $null
try {
if ($r.lease) {
    $map = [IO.MemoryMappedFiles.MemoryMappedFile]::OpenExisting('Local\PiComputerUse-' + $r.lease)
    $state = $map.CreateViewAccessor()
}
function Assert-Control {
    [SessionGuard]::Check()
    if ($state -and !$state.ReadInt32(0)) { throw "Computer control stopped" }
}
function Wait-Until($clock, [double]$ms) {
    while (($remaining = $ms - $clock.Elapsed.TotalMilliseconds) -gt 0) {
        Assert-Control
        [Threading.Thread]::Sleep([int][Math]::Min(20.0, [Math]::Ceiling($remaining)))
    }
}
function Move-Pointer([int]$x, [int]$y, $steps, $duration) {
    Assert-Control
    $from = Read-Cursor
    $dx = $x - $from.x
    $dy = $y - $from.y
    if ($duration -or ($steps -and ($dx*$dx + $dy*$dy) -ge 64)) {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $index = 0
        foreach ($step in $steps) {
            $index++
            if ($duration) { Wait-Until $clock ($index * $duration / ($steps.Count + 1)) }
            Assert-Control
            $px = [int]($from.x + $step*$dx)
            $py = [int]($from.y + $step*$dy)
            foreach ($m in $r.monitors) {
                if ($px -ge $m.x -and $px -lt ($m.x + $m.width) -and $py -ge $m.y -and $py -lt ($m.y + $m.height)) {
                    [DesktopNative]::Move($px, $py)
                    break
                }
            }
            if (!$duration) { Wait-Until $clock ($index * 1000 / 60) }
        }
        if ($duration) { Wait-Until $clock $duration }
    }
    # Publish a one-way hint before the warp. A real drag sample, physical
    # movement or ordinary animated approach must never wait for the HUD.
    if ($state -and !$held -and !$steps -and !$duration -and ($dx*$dx + $dy*$dy) -ge 64) {
        $state.Write(20, [int]$x)
        $state.Write(24, [int]$y)
        $state.Write(32, [Diagnostics.Stopwatch]::GetTimestamp())
    }
    Assert-Control
    [DesktopNative]::Move($x, $y)
}
function Read-Focus {
    $handles = [DesktopNative]::KeyboardTarget()
    $w = [DesktopNative]::Describe([IntPtr]$handles[0])
    if (!$w) { throw "Cannot identify foreground window" }
    $result = @{window=$w; focusId="win:$($handles[0]):$($handles[1])"}
    # Custom controls may only expose the native window. Never read ValuePattern.
    try {
        Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, WindowsBase
        $e = [Windows.Automation.AutomationElement]::FocusedElement
        if ($e) {
            $info = $e.Current
            $element = @{role=$info.ControlType.ProgrammaticName; enabled=$info.IsEnabled; password=$info.IsPassword}
            $result.element = $element
            $result.focusId += ":" + ($e.GetRuntimeId() -join ".")
            if (!$element.password) {
                $name = [string]$info.Name
                $element.name = $name.Substring(0, [Math]::Min(160,$name.Length))
            }
            $rect = $info.BoundingRectangle
            if (!$rect.IsEmpty -and $rect.Width -gt 0 -and $rect.Height -gt 0) {
                $element.bounds = @{x=[int]$rect.X; y=[int]$rect.Y; width=[int]$rect.Width; height=[int]$rect.Height}
            }
        }
    } catch {}
    $current = [DesktopNative]::KeyboardTarget()
    if ($current[0] -ne $handles[0] -or $current[1] -ne $handles[1]) { throw "Focus changed. Run focus again." }
    return $result
}
if ($r.action -in "status","windows","focus") {
    $monitors = @(foreach ($screen in [Windows.Forms.Screen]::AllScreens) {
        $b = $screen.Bounds
        @{id=$screen.DeviceName; primary=$screen.Primary; x=$b.X; y=$b.Y; width=$b.Width; height=$b.Height}
    })
    $result = @{ windowsSessionId=$windowsSessionId; monitors=$monitors; cursor=(Read-Cursor); mouse=$true; keyboard=$true; focusAvailable=$true;
                 capture=$true; listWindows=$true; notes=@(); uia=$true; nativeEvents=$true }
    try { Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes } catch {
        $result.uia=$false
        $result.notes=@("UI Automation unavailable")
    }
    $result.uiaActions = $result.uia
    if ($r.action -eq "windows") { $result.windows = @([DesktopNative]::Windows().ToArray()) }
    if ($r.action -eq "focus") { $result.focused = Read-Focus }
    Write-Json $result
    return
}

function Send-KeyboardStep($step) {
    $target = Read-Focus
    if (($step.focusId -and $target.focusId -cne $step.focusId) -or
        ($r.guard -and $target.window.id -cne $r.guard.id)) { throw "Focus changed. Run focus again." }
    if ($step.action -eq "type" -and $target.element.password) { throw "Cannot type into a protected field" }
    $ids = $target.focusId.Split(':')
    Assert-Control
    $text = [string]$step.text
    if ($step.action -ne 'type' -or (!$step.typeDelayMs -and !$text.Contains("`n"))) {
        [DesktopNative]::Send([long]$ids[1], [long]$ids[2], $text, [ushort[]]$step.chord.windows)
        return
    }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $lastCheck = 0
    for ($i=0; $i -lt $text.Length;) {
        $enter = $text[$i] -eq "`n"
        # Recheck UIA after a line break (it can submit a form), before Enter,
        # and periodically during paced typing. Send also checks the HWND each time.
        if ($i -and ($enter -or $text[$i-1] -eq "`n" -or $clock.ElapsedMilliseconds - $lastCheck -ge 80)) {
            $current = Read-Focus
            if ($current.focusId -cne $target.focusId) { throw 'Focus changed. Run focus again.' }
            if ($current.element.password) { throw 'Cannot type into a protected field' }
            $lastCheck = $clock.ElapsedMilliseconds
        }
        Assert-Control
        $start = $clock.Elapsed.TotalMilliseconds
        if ($enter) {
            [DesktopNative]::Send([long]$ids[1], [long]$ids[2], '', [ushort[]]@(13))
            $i++
        } else {
            $n = if ($step.typeDelayMs) { if ([char]::IsSurrogatePair($text,$i)) { 2 } else { 1 } }
                 else { $end = $text.IndexOf("`n",$i); if ($end -lt 0) { $text.Length-$i } else { $end-$i } }
            [DesktopNative]::Send([long]$ids[1], [long]$ids[2], $text.Substring($i,$n), $null)
            $i += $n
        }
        if ($i -lt $text.Length) {
            $pause = [int]$step.typeDelayMs
            if ($enter) { $pause = [Math]::Max(50,$pause) }
            Wait-Until $clock ($start + $pause)
        }
    }
}
function Write-Capture($area, [byte[]]$prefix) {
    # A screen DC supplies RGB, not valid per-pixel alpha. The default Bitmap
    # is ARGB: encoding its spare byte can turn a translucent cursor halo into
    # a disk in the PNG. Capture opaque pixels, without CAPTUREBLT or a cursor.
    $bmp = [Drawing.Bitmap]::new([int]$area.width, [int]$area.height, [Drawing.Imaging.PixelFormat]::Format24bppRgb)
    $encoded = [IO.MemoryStream]::new()
    try {
        Assert-Control
        if ($state -and !$state.ReadInt32(8)) {
            throw "Windows cannot exclude the control indicator from capture. Check desktop composition and Windows 10 version 2004 or later."
        }
        $g = [Drawing.Graphics]::FromImage($bmp)
        try {
            $g.CopyFromScreen([int]$area.x, [int]$area.y, 0, 0, $bmp.Size, [Drawing.CopyPixelOperation]::SourceCopy)
        } finally { $g.Dispose() }
        Assert-Control
        $bmp.Save($encoded, [Drawing.Imaging.ImageFormat]::Png)
        Assert-Control
        $length = $encoded.Length + $prefix.Length
        if ($length -gt 32MB) { throw "Desktop result exceeds 32 MiB. Use a smaller region." }
        if ($serving) {
            $header = [Text.Encoding]::ASCII.GetBytes("PI1 $length`n")
            $outputStream.Write($header, 0, $header.Length)
        }
        if ($prefix) { $outputStream.Write($prefix, 0, $prefix.Length) }
        $encoded.WriteTo($outputStream)
        $outputStream.Flush()
    } finally {
        $encoded.Dispose(); $bmp.Dispose()
    }
}
function Read-UiaItem($element, $depth, $window, $filter) {
    $info = $element.Current
    # Never read a password control's name, value, descendants or patterns.
    if ($info.IsPassword) { return }
    $role = $info.ControlType.ProgrammaticName
    if ($filter.role -and $filter.role -cne $role) { return }
    $aid = [string]$info.AutomationId
    if ($filter.automationId -and $filter.automationId -cne $aid) { return }
    $name = [string]$info.Name
    if ($filter.name -and $filter.name -cne $name) { return }
    $entry = @{depth=$depth; role=$role; name=$name.Substring(0,[Math]::Min(160,$name.Length));
               enabled=$info.IsEnabled; focused=$info.HasKeyboardFocus; focusable=$info.IsKeyboardFocusable}
    if ($aid -and $aid.Length -le 160) { $entry.automationId = $aid }
    $rect = $info.BoundingRectangle
    if (!$info.IsOffscreen -and !$rect.IsEmpty -and $rect.Width -ge 1 -and $rect.Height -ge 1) {
        $entry.bounds = @{x=[int]$rect.X; y=[int]$rect.Y; width=[int]$rect.Width; height=[int]$rect.Height}
    }
    $ops = @()
    if ($element.GetCurrentPropertyValue([Windows.Automation.AutomationElement]::IsInvokePatternAvailableProperty)) { $ops += 'invoke' }
    if ($element.GetCurrentPropertyValue([Windows.Automation.AutomationElement]::IsTogglePatternAvailableProperty)) {
        $ops += 'toggle'
        $entry.toggle = $element.GetCurrentPropertyValue([Windows.Automation.TogglePattern]::ToggleStateProperty, $true)
        if ($entry.toggle -isnot [Windows.Automation.ToggleState]) { $entry.Remove('toggle'); return $entry }
        $entry.toggle = $entry.toggle.ToString()
    }
    if ($element.GetCurrentPropertyValue([Windows.Automation.AutomationElement]::IsSelectionItemPatternAvailableProperty)) {
        $ops += 'select'
        $entry.selected = $element.GetCurrentPropertyValue([Windows.Automation.SelectionItemPattern]::IsSelectedProperty, $true)
        if ($entry.selected -isnot [bool]) { $entry.Remove('selected'); return $entry }
    }
    if ($ops.Count -and $entry.bounds -and $entry.enabled) {
        $runtime = $element.GetRuntimeId() -join '.'
        if ($runtime) {
            $entry.operations = $ops
            $entry.element = [DesktopNative]::ElementRef(@($window, $info.ProcessId, $runtime, $role, $aid, $name,
                $info.ClassName, ($ops -join ','), $entry.toggle, $entry.selected))
        }
    }
    return $entry
}
function Read-UiaTree($root, $window, $filter, $wanted) {
    $walker = [Windows.Automation.TreeWalker]::ControlViewWalker
    $tree = @{elements=[Collections.ArrayList]::new(); truncated=$false; visited=0}
    function Visit-Element($element, $depth) {
        Assert-Control
        if ($depth -gt 15 -or $tree.visited -ge 200) { $tree.truncated=$true; return }
        $tree.visited++
        try {
            if ($element.Current.IsPassword) { return }
            $entry = Read-UiaItem $element $depth $window $filter
            if ($entry -and (!$filter -or $entry.bounds)) {
                if ($wanted -and $entry.element -ceq $wanted) {
                    if ($tree.target) { throw 'Ambiguous UIA element. Inspect again.' }
                    $tree.target = $element
                }
                [void]$tree.elements.Add($entry)
            }
            $child = $walker.GetFirstChild($element)
            while ($child) {
                if ($tree.visited -ge 200 -or $depth -ge 15) { $tree.truncated=$true; break }
                Visit-Element $child ($depth+1)
                $child = $walker.GetNextSibling($child)
            }
        } catch [Windows.Automation.ElementNotAvailableException] { $tree.truncated=$true }
    }
    Visit-Element $root 0
    return $tree
}
function Invoke-UiaItem($element) {
    if (!$element) { throw 'Stale or unavailable UIA element. Inspect again.' }
    $pattern = switch ($r.operation) {
        'invoke' { [Windows.Automation.InvokePattern]::Pattern }
        'toggle' { [Windows.Automation.TogglePattern]::Pattern }
        'select' { [Windows.Automation.SelectionItemPattern]::Pattern }
        default { throw 'Unsupported UIA operation' }
    }
    $provider = $null
    if (!$element.TryGetCurrentPattern($pattern, [ref]$provider)) { throw 'Unsupported UIA pattern. Inspect again.' }
    $item = Read-UiaItem $element 0 $r.guard.id $null
    if (!$item -or $item.element -cne $r.element -or $item.operations -cnotcontains $r.operation) {
        throw 'UIA element changed. Inspect again.'
    }
    $b = $item.bounds
    Assert-Window
    [DesktopNative]::CheckPoint(([int]$b.x + [Math]::Floor($b.width/2)), ([int]$b.y + [Math]::Floor($b.height/2)), $r.guard.id)
    if ([DesktopNative]::GetForegroundWindow().ToInt64().ToString() -ne $r.guard.id) { throw 'UIA requires the foreground window' }
    Assert-Control
    # No coordinate fallback, repeated invocation or arbitrary method names.
    switch ($r.operation) {
        'invoke' { $provider.Invoke() }
        'toggle' { $provider.Toggle() }
        'select' { $provider.Select() }
    }
}
function Read-UiaCondition($result) {
    $w = [DesktopNative]::Describe([IntPtr]([long]$watch.window))
    if (!$w -or $watchRoot.Current.ProcessId -ne $watchProcess) { throw 'UIA window changed. Inspect again.' }
    $filter = $watch.control
    $tree = Read-UiaTree $watchRoot $watch.window $filter $null
    if ($tree.truncated) { throw 'UIA tree incomplete; cannot confirm control condition' }
    if ($tree.elements.Count -gt 1) { throw 'Ambiguous UIA selector. Specify a unique name, role or automationId.' }
    $found = $tree.elements.Count -eq 1
    $result.window = $w
    $result.control = $null
    if ($found) { $result.control = $tree.elements[0] }
    if ($watch.condition -eq 'controlGone') { return !$found }
    if (!$found) { return $false }
    foreach ($key in 'enabled','selected','toggle') {
        if ($null -ne $filter.$key -and (!$result.control.ContainsKey($key) -or $filter.$key -cne $result.control[$key])) { return $false }
    }
    return $true
}
function Read-EventWindows {
    $all = [DesktopNative]::Windows()
    if ($all.Count -ge 150) { throw 'Window list truncated; cannot verify event' }
    foreach ($w in $all) {
        if ((!$watch.window -or $w.id -ceq $watch.window) -and
            (!$watch.title -or $w.title.IndexOf([string]$watch.title, [StringComparison]::OrdinalIgnoreCase) -ge 0)) { $w }
    }
}
function Wait-DesktopEvent {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $samples = $signals = 0
    $matched = $false
    $result = @{source='winEvent'; condition=$watch.condition}
    do {
        Assert-Control
        $samples++
        if ($watch.control) {
            $result.source = 'uia'
            $matched = Read-UiaCondition $result
        } elseif ($watch.condition -eq 'focusChanged') {
            $current = $null
            try { $current = Read-Focus } catch {
                # Transitions can briefly have no stable keyboard target.
                if ($_.Exception.Message -notmatch 'No stable foreground|Cannot identify foreground|Focus changed') { throw }
            }
            $result.window = $current.window
            $result.focusId = $current.focusId
            $matched = $current -and $current.focusId -cne $priorFocus
        } elseif ($watch.condition -eq 'foregroundChanged') {
            $w = [DesktopNative]::Describe([DesktopNative]::GetForegroundWindow())
            $result.window = $w
            $matched = $w -and $w.id -ne $priorForeground -and (!$watch.window -or $w.id -ceq $watch.window) -and
                (!$watch.title -or $w.title.IndexOf([string]$watch.title, [StringComparison]::OrdinalIgnoreCase) -ge 0)
        } else {
            $found = @(Read-EventWindows)
            if ($watch.condition -eq 'window' -and $priorWindows) {
                $found = @($found | Where-Object { $priorWindows -notcontains $_.id })
            }
            $result.window = $found[0]
            $matched = if ($watch.condition -eq 'windowGone') { $found.Count -eq 0 } else { $found.Count -gt 0 }
        }
        $now = $clock.ElapsedMilliseconds
        if ($matched -or $now -ge $watch.timeoutMs) { break }
        # Periodically reconcile providers which omit accessibility events.
        # Lease checks never enumerate windows or query UIA.
        $next = [Math]::Min([long]$watch.timeoutMs, [long]($now + $watch.intervalMs))
        while (($left = $next - $clock.ElapsedMilliseconds) -gt 0) {
            Assert-Control
            if ($listener.Wait([int][Math]::Min([long]50, [long]$left))) { $signals++; break }
        }
    } while ($true)
    Assert-Control
    $result.matched = [bool]$matched
    $result.timedOut = !$matched
    $result.waitedMs = $clock.ElapsedMilliseconds
    $result.samples = $samples
    $result.signals = $signals
    return $result
}
if ($r.eventWait) {
    $watch = $r.eventWait
    $priorWindows = @()
    $priorFocus = $watch.focusId
    $priorForeground = $null
    Assert-Control
    if ($watch.control) {
        Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, WindowsBase
        $handle = [IntPtr]([long]$watch.window)
        if (![DesktopNative]::Describe($handle)) { throw 'UIA waits require a visible window' }
        $watchRoot = [Windows.Automation.AutomationElement]::FromHandle($handle)
        $watchProcess = $watchRoot.Current.ProcessId
        $listener = [UiaEvents]::new()
        $scope = [Windows.Automation.TreeScope]::Subtree
        $properties = [Windows.Automation.AutomationProperty[]]@(
            [Windows.Automation.AutomationElement]::IsEnabledProperty,
            [Windows.Automation.AutomationElement]::IsOffscreenProperty,
            [Windows.Automation.AutomationElement]::NameProperty,
            [Windows.Automation.AutomationElement]::AutomationIdProperty,
            [Windows.Automation.TogglePattern]::ToggleStateProperty,
            [Windows.Automation.SelectionItemPattern]::IsSelectedProperty)
        $method = [UiaEvents].GetMethod('Notify')
        $structure = [Delegate]::CreateDelegate([Windows.Automation.StructureChangedEventHandler], $listener, $method)
        $property = [Delegate]::CreateDelegate([Windows.Automation.AutomationPropertyChangedEventHandler], $listener, $method)
        [Windows.Automation.Automation]::AddStructureChangedEventHandler($watchRoot, $scope, $structure)
        $structureHandler = $structure
        [Windows.Automation.Automation]::AddAutomationPropertyChangedEventHandler($watchRoot, $scope, $property, $properties)
        $propertyHandler = $property
    } else {
        $listener = [DesktopEvents]::new($watch.condition -eq 'focusChanged')
    }
    if ($r.action -eq 'waitUntil') {
        $observed = Wait-DesktopEvent
        Write-Frame ([Text.Encoding]::UTF8.GetBytes(($observed | ConvertTo-Json -Depth 8 -Compress)))
        return
    }
    # Subscribe and take the baseline before even the first sequence step.
    switch ($watch.condition) {
        'focusChanged' { $priorFocus = (Read-Focus).focusId }
        'foregroundChanged' { $priorForeground = [DesktopNative]::GetForegroundWindow().ToInt64().ToString() }
        'window' { $priorWindows = @(Read-EventWindows | ForEach-Object { $_.id }) }
        'windowGone' { if (!(Read-EventWindows)) { throw 'No matching window to close before input' } }
        default {
            if (!$watch.control) { throw 'Unknown desktop event' }
            if (Read-UiaCondition @{}) { throw 'UIA condition already met before input. Inspect again.' }
        }
    }
    Assert-Control
}
if ($r.action -in "type","key") {
    Send-KeyboardStep $r
    Write-Json @{sent=$true}
    return
}
function Assert-Window {
    if (!$r.guard) { return }
    $w = [DesktopNative]::Describe([IntPtr]([long]$r.guard.id))
    foreach ($k in "id","title","x","y","width","height") {
        if (!$w -or $w.$k -cne $r.guard.$k) { throw "Window changed. Observe again." }
    }
}
Assert-Window
if ($r.action -in 'inspect','uia') {
    if (!$r.guard.id) { throw 'Select a UIA window' }
    Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, WindowsBase
    $root = [Windows.Automation.AutomationElement]::FromHandle([IntPtr]([long]$r.guard.id))
    $tree = Read-UiaTree $root $r.guard.id $null $r.element
    if ($r.action -eq 'inspect') {
        Write-Json @{elements=$tree.elements.ToArray(); truncated=$tree.truncated}
    } else {
        Invoke-UiaItem $tree.target
        Write-Json @{sent=$true}
    }
    return
}
if ($r.action -eq "screenshot") {
    Write-Capture $r $null
    return
}
if ($r.action -notin "sequence","click","move","scroll") { throw "Unknown desktop action. Reload the extension." }
$steps = @($r)
if ($r.action -eq "sequence") { $steps = @($r.steps) }
$held = 0
$mods = 0
if (!$state -and ($steps | Where-Object { $_.modifiers })) { throw 'Windows pointer modifiers require the control indicator' }
function Release-Modifiers {
    if ($mods) {
        [DesktopNative]::Modifier($mods, $false)
        $state.Write(16, [int]0)
    }
}
$index = 0
try {
    foreach ($step in $steps) {
        $index++
        Assert-Control
        if ($step.action -eq "wait") {
            Wait-Until ([Diagnostics.Stopwatch]::StartNew()) $step.ms
            continue
        }
        if ($step.action -in "type","key") {
            Send-KeyboardStep $step
            continue
        }
        if ($step.action -eq "mouseup") {
            # Allow the application to consume the last drag motion before release.
            [Threading.Thread]::Sleep(20)
            [DesktopNative]::Release($held)
            $held = 0
            if ($state) { $state.Write(4, [int]0) }
            Release-Modifiers
            $mods = 0
            continue
        }
        if ($null -ne $step.x) {
            $x = [int]$step.x
            $y = [int]$step.y
            Move-Pointer $x $y $step.motion $step.durationMs
        } else {
            $point = Read-Cursor
            $x = $point.x
            $y = $point.y
        }
        if ($held) { continue }
        Assert-Window
        [DesktopNative]::Target($x, $y, $r.guard.id)
        Assert-Control
        if ($step.action -eq "move") { continue }
        if ($step.modifiers) {
            [DesktopNative]::CheckModifiers()
            foreach ($key in $step.modifiers) { $mods = $mods -bor @{shift=1;ctrl=2;alt=4}[$key] }
            # The indicator owns emergency cleanup if SSH or the worker exits.
            $state.Write(16, [int]$mods)
            [DesktopNative]::Modifier($mods, $true)
            Assert-Control
            [DesktopNative]::Target($x, $y, $r.guard.id)
        }
        if ($step.action -eq "scroll") {
            [DesktopNative]::Pointer($x, $y, 0x0800, (-120 * $step.delta), 0)
            Release-Modifiers
            $mods = 0
            continue
        }
        $down = @{left=2; right=8; middle=32}[$step.button]
        $up = 2 * $down
        if ($step.action -eq "mousedown") {
            $held = $up
            if ($state) { $state.Write(4, [int]$up) }
            [DesktopNative]::Pointer($x, $y, $down, 0, 0)
            [Threading.Thread]::Sleep(25)
            continue
        }
        for ($n=0; $n -lt $step.count; $n++) {
            if ($n) {
                [Threading.Thread]::Sleep(85)
                Assert-Control
                [DesktopNative]::Move($x, $y)
                [DesktopNative]::Target($x, $y, $r.guard.id)
            }
            if ($step.holdMs -eq 0) {
                [DesktopNative]::Pointer($x, $y, $down, 0, $up)
            } else {
                $held = $up
                if ($state) { $state.Write(4, [int]$up) }
                [DesktopNative]::Pointer($x, $y, $down, 0, 0)
                $hold = if ($null -eq $step.holdMs) { 20 } else { $step.holdMs }
                Wait-Until ([Diagnostics.Stopwatch]::StartNew()) $hold
                [DesktopNative]::Release($held)
                $held = 0
                if ($state) { $state.Write(4, [int]0) }
            }
        }
        Release-Modifiers
        $mods = 0
    }
} catch {
    if ($r.action -eq "sequence") { throw "Step ${index}: $($_.Exception.Message)" }
    throw
} finally {
    try {
        if ($held) {
            [DesktopNative]::Release($held)
            if ($state) { $state.Write(4, [int]0) }
        }
    } finally { Release-Modifiers }
}
Write-Json @{cursor=(Read-Cursor); completed=$index}
} finally {
    try {
        try {
            if ($propertyHandler) { [Windows.Automation.Automation]::RemoveAutomationPropertyChangedEventHandler($watchRoot, $propertyHandler) }
        } finally {
            if ($structureHandler) { [Windows.Automation.Automation]::RemoveStructureChangedEventHandler($watchRoot, $structureHandler) }
        }
    } finally {
        if ($listener) { $listener.Dispose() }
        if ($state) { $state.Dispose() }
        if ($map) { $map.Dispose() }
    }
}
}
if ($serving) {
    if ($features) { Write-Frame ([Text.Encoding]::ASCII.GetBytes('region-v1')) }
    else { Write-Frame ([byte[]]@()) }
    while ($null -ne ($line = [Console]::ReadLine())) {
        $request = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($line)) | ConvertFrom-Json
        try { Invoke-DesktopRequest $request }
        catch {
            # Only recover known request errors after the input finally block.
            # I/O errors or an unconfirmed release must terminate the worker.
            $message = $_.Exception.Message
            $guardError = 'Windows desktop unavailable:|Target window is covered|Window changed|Focus changed|protected field|Action completed but capture failed'
            $uiaGuard = '^(Ambiguous UIA|Stale or unavailable UIA|UIA element changed|UIA requires the foreground|UIA condition already met|Unsupported UIA pattern)'
            if (!$features -or ($message -notmatch $guardError -and $message -notmatch $uiaGuard) -or $_.Exception.GetBaseException() -is [IO.IOException]) { throw }
            Write-Frame ([Text.Encoding]::UTF8.GetBytes('!' + $message))
        }
    }
} else {
    Invoke-DesktopRequest $r
}
