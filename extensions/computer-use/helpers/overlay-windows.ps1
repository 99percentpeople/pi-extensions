$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$r = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('__REQUEST__')) | ConvertFrom-Json
$name = 'Local\PiComputerUse-' + $r.lease
# Shared state: alive, pending button-up, capture ready, pulse, modifier mask,
# instant target x/y at 20/24 and monotonic timestamp at 32.
if ($r.action -in "dismiss","renew") {
    $map = [IO.MemoryMappedFiles.MemoryMappedFile]::OpenExisting($name)
    $state = $map.CreateViewAccessor()
    try {
        if ($r.action -eq "renew") { $state.Write(12, [int]1) }
        else { $state.Write(0, [int]0) }
    } finally { $state.Dispose(); $map.Dispose() }
    return
}
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
// __SESSION_GUARD__
public static class VisualNative {
    [StructLayout(LayoutKind.Sequential)] public struct Point { public int x, y; }
    [DllImport("user32.dll")] public static extern bool GetCursorPos(out Point point);
    [DllImport("Magnification.dll")] public static extern bool MagInitialize();
    [DllImport("Magnification.dll")] public static extern bool MagShowSystemCursor(bool show);
    [DllImport("Magnification.dll")] public static extern bool MagUninitialize();
    [DllImport("user32.dll")] public static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint dx, uint dy, uint data, UIntPtr extra);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr mode);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern short GetAsyncKeyState(int key);
    [DllImport("user32.dll")] static extern bool SetWindowDisplayAffinity(IntPtr h, uint affinity);
    [DllImport("user32.dll")] static extern bool GetWindowDisplayAffinity(IntPtr h, out uint affinity);
    [DllImport("dwmapi.dll")] static extern int DwmFlush();
    public static bool Exclude(IntPtr h) {
        const uint exclude = 0x11; // WDA_EXCLUDEFROMCAPTURE, not WDA_MONITOR
        uint actual;
        return SetWindowDisplayAffinity(h, exclude) && GetWindowDisplayAffinity(h, out actual) && actual == exclude;
    }
    public static bool CaptureReady(IntPtr[] layers) {
        // Wait once for the first composed frame, after the arrow has become
        // visible. A successful setter alone does not confirm exclusion.
        if (layers.Length == 0 || DwmFlush() != 0) return false;
        foreach (IntPtr h in layers) {
            uint actual;
            if (!GetWindowDisplayAffinity(h, out actual) || actual != 0x11) return false;
        }
        return true;
    }
    [DllImport("user32.dll")] static extern int GetWindowLong(IntPtr h, int index);
    [DllImport("user32.dll")] static extern int SetWindowLong(IntPtr h, int index, int value);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int height, uint flags);
    // Only animate an explicit AI warp that has actually reached its target.
    // A new target replaces the previous flight, never queues behind it.
    static long consumed, started;
    static Point origin, target;
    static bool flying;
    public static Point Glide(Point real, int lastX, int lastY, int x, int y, long stamp, long now) {
        double ms = 1000.0 / System.Diagnostics.Stopwatch.Frequency;
        if (stamp > consumed && real.x == x && real.y == y) {
            consumed = stamp;
            flying = now >= stamp && (now - stamp) * ms < 80 && (real.x != lastX || real.y != lastY);
            started = stamp; // include the time until the first HUD frame
            origin = new Point { x=lastX, y=lastY };
            target = real;
        }
        if (!flying) return real;
        double t = (now - started) * ms / 80.0;
        if (real.x != target.x || real.y != target.y || t >= 1) {
            flying = false;
            return real;
        }
        double f = t * (2 - t); // ease out
        return new Point {
            x=(int)Math.Round(origin.x + (real.x - origin.x) * f),
            y=(int)Math.Round(origin.y + (real.y - origin.y) * f)
        };
    }
    // Rotate along the shortest arc using the displayed arrow's direction.
    static double angle, heading;
    static long lastTick, lastMotion;
    public static int Turn(int dx, int dy, long now) {
        if (dx != 0 || dy != 0) {
            heading = Math.Atan2(dy, dx) * 180 / Math.PI + 135;
            lastMotion = now;
        }
        if (now - lastMotion > 45) heading = 0;
        double delta = (heading - angle + 540) % 360 - 180;
        angle += delta * (1 - Math.Exp(-(now - lastTick) / 30.0));
        angle = (angle + 540) % 360 - 180;
        lastTick = now;
        return (int)Math.Round(angle);
    }
    public static void Prepare(IntPtr h) {
        // WS_EX_TRANSPARENT, TOOLWINDOW, NOACTIVATE and LAYERED
        const int flags = 0x080800A0;
        SetWindowLong(h, -20, GetWindowLong(h,-20) | flags);
        if ((GetWindowLong(h,-20) & flags) != flags) throw new Exception("Cannot make indicator non-interactive");
    }
    public static void Place(IntPtr h, int x, int y, int w, int height) {
        if (!SetWindowPos(h, new IntPtr(-1), x, y, w, height, 0x0010))
            throw new Exception("Cannot position control indicator");
    }
}
'@
if ([VisualNative]::SetThreadDpiAwarenessContext([IntPtr](-4)) -eq [IntPtr]::Zero) {
    throw 'Per-monitor DPI awareness unavailable'
}
[void][SessionGuard]::Begin([int]$r.windowsSessionId)
Add-Type -AssemblyName PresentationCore,PresentationFramework,WindowsBase,System.Windows.Forms

# Static WPF geometry only. The controlled desktop and tool arguments never
# supply markup. Each display lays out the same logical units at its own DPI.
function New-Frame {
    $grid = [Windows.Markup.XamlReader]::Parse(@'
<Grid xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation">
  <Border HorizontalAlignment="Center" VerticalAlignment="Top" Margin="0,10,0,0" Background="#F0202230"
          BorderThickness="1" BorderBrush="#406F7895" CornerRadius="17" Height="34" Padding="14,0">
    <StackPanel Orientation="Horizontal" VerticalAlignment="Center" TextElement.FontFamily="Segoe UI" TextElement.FontSize="13">
      <Ellipse Width="7" Height="7" Fill="#A2A4FF" Margin="0,0,8,0"/>
      <TextBlock Text="AI in control" FontWeight="SemiBold" Foreground="#FAFAFF" VerticalAlignment="Center"/>
      <Rectangle Width="1" Height="14" Fill="#485263" Margin="12,0"/>
      <Border CornerRadius="4" Background="#3C4053" BorderBrush="#62667A" BorderThickness="1" Padding="5,0,5,1">
        <TextBlock Text="Esc" FontSize="12" Foreground="#F0F0FF"/>
      </Border>
      <TextBlock Text="to exit" Margin="6,0,0,0" Foreground="#CDD0DF" VerticalAlignment="Center"/>
    </StackPanel>
  </Border>
</Grid>
'@)
    foreach ($side in "Top","Bottom","Left","Right") {
        $bar = [Windows.Controls.Border]::new()
        $brush = [Windows.Media.LinearGradientBrush]::new()
        $brush.StartPoint = [Windows.Point]::new([int]($side -eq "Right"), [int]($side -eq "Bottom"))
        $brush.EndPoint = [Windows.Point]::new([int]($side -eq "Left"), [int]($side -eq "Top"))
        $brush.GradientStops.Add([Windows.Media.GradientStop]::new([Windows.Media.Color]::FromArgb(58,133,146,248),0))
        $brush.GradientStops.Add([Windows.Media.GradientStop]::new([Windows.Media.Color]::FromArgb(18,133,146,248),0.38))
        $brush.GradientStops.Add([Windows.Media.GradientStop]::new([Windows.Media.Color]::FromArgb(0,133,146,248),1))
        $bar.Background = $brush
        if ($side -in "Top","Bottom") { $bar.Height = 14; $bar.VerticalAlignment = $side }
        else { $bar.Width = 14; $bar.HorizontalAlignment = $side }
        [void]$grid.Children.Insert(0,$bar)
    }
    return $grid
}

function New-Arrow {
    return [Windows.Markup.XamlReader]::Parse(@'
<Canvas xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation" Width="40" Height="40">
  <Canvas.RenderTransform><RotateTransform CenterX="20" CenterY="20"/></Canvas.RenderTransform>
  <Ellipse Width="25" Height="25" Canvas.Left="13" Canvas.Top="13">
    <Ellipse.Fill><RadialGradientBrush><GradientStop Color="#407B76FB" Offset="0"/>
      <GradientStop Color="#007B76FB" Offset="1"/></RadialGradientBrush></Ellipse.Fill>
  </Ellipse>
  <Path Data="M20 20 L33.5 25.5 L28 28 L25.5 33.5 Z" Fill="#5956CA" Stroke="White" StrokeThickness="1.25" StrokeLineJoin="Round"/>
  <Path Data="M21.5 21.5 L32 25.5 L27.8 27.3 Z" Fill="#908CFF"/>
</Canvas>
'@)
}

$windows = [Collections.ArrayList]::new()
$layers = [Collections.Generic.List[IntPtr]]::new()
function New-Layer($content, $x, $y, $w, $height) {
    $win = [Windows.Window]::new()
    [void]$windows.Add($win)
    $win.WindowStyle = 'None'
    $win.ResizeMode = 'NoResize'
    $win.WindowStartupLocation = 'Manual'
    $win.ShowActivated = $false
    $win.ShowInTaskbar = $false
    $win.Focusable = $false
    $win.IsHitTestVisible = $false
    $win.AllowsTransparency = $true
    $win.Background = [Windows.Media.Brushes]::Transparent
    $win.Topmost = $true
    $win.Width = 1
    $win.Height = 1
    $win.Content = $content
    $handle = [Windows.Interop.WindowInteropHelper]::new($win).EnsureHandle()
    [VisualNative]::Prepare($handle)
    $win.Show()
    [VisualNative]::Place($handle, $x, $y, $w, $height)
    # WDA_EXCLUDEFROMCAPTURE keeps the layer on the monitor. Older Windows
    # builds treat it as WDA_MONITOR, which blacks out the entire frame.
    if (!$r.preview -and [Environment]::OSVersion.Version.Build -ge 19041 -and [VisualNative]::Exclude($handle)) {
        $layers.Add($handle)
    }
    return $handle
}

$map = [IO.MemoryMappedFiles.MemoryMappedFile]::CreateNew($name, 40)
$state = $map.CreateViewAccessor()
$magnifier = $false
$masked = $false
$state.Write(0, [int]1)
$state.Write(8, [int]0)
try {
    foreach ($m in $r.monitors) {
        [void](New-Layer (New-Frame) $m.x $m.y $m.width $m.height)
    }
    $p = [VisualNative+Point]::new()
    if (![VisualNative]::GetCursorPos([ref]$p)) { throw "Cannot read the system pointer" }
    $preview = $r.preview
    $prevX = $p.x
    $prevY = $p.y
    $arrow = New-Arrow
    $arrow.Opacity = 0.0
    $marker = New-Layer $arrow ($prevX-20) ($prevY-20) 40 40
    $lastX = $lastY = $null
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $end = if ($r.preview) { 12000 } else { 35000 }
    $ping = 60
    $message = 'PI-HUD-READY'
    while ($state.ReadInt32(0) -eq 1 -and $clock.ElapsedMilliseconds -lt $end) {
        [Windows.Forms.Application]::DoEvents()
        try { [SessionGuard]::Check() } catch {
            $state.Write(0, [int]0)
            [Console]::WriteLine('PI-HUD-DESKTOP-LOST')
            [Console]::Out.Flush()
            break
        }
        if ([VisualNative]::GetAsyncKeyState(27) -lt 0) {
            $state.Write(0, [int]0)
            [Console]::WriteLine("PI-HUD-ESC")
            [Console]::Out.Flush()
            break
        }
        if ($state.ReadInt32(12)) {
            $end = $clock.ElapsedMilliseconds + 35000
            $state.Write(12, [int]0)
        }
        if (![VisualNative]::GetCursorPos([ref]$p)) { throw "Cannot track the system pointer" }
        if ($preview -and ($p.x -ne $prevX -or $p.y -ne $prevY)) { $preview = $false }
        $scale = [VisualNative]::GetDpiForWindow($marker) / 96.0
        if ($preview) {
            $frame = $r.path[([int][Math]::Floor($clock.ElapsedMilliseconds * 0.06) % $r.path.Count)]
            $px = $frame.x
            $py = $frame.y
            $angle = $frame.angle
            $near = [Math]::Abs($p.x-$px) -lt 12*$scale -and [Math]::Abs($p.y-$py) -lt 12*$scale
            $arrow.Opacity = if ($near) { 0.0 } else { 1.0 }
        } else {
            if (!$masked) {
                # Change visibility only, never replace system cursor resources.
                $magnifier = [VisualNative]::MagInitialize()
                $masked = $magnifier -and [VisualNative]::MagShowSystemCursor($false)
                if (!$masked) { throw "Cannot hide system cursor for the control indicator" }
                $arrow.Opacity = 1.0
            }
            $stamp = $state.ReadInt64(32)
            $tip = [VisualNative]::Glide($p, $prevX, $prevY, $state.ReadInt32(20), $state.ReadInt32(24), $stamp, [Diagnostics.Stopwatch]::GetTimestamp())
            $px = $tip.x
            $py = $tip.y
            $angle = [VisualNative]::Turn(($px-$prevX), ($py-$prevY), $clock.ElapsedMilliseconds)
            $prevX = $px
            $prevY = $py
        }
        if ($arrow.RenderTransform.Angle -ne $angle) { $arrow.RenderTransform.Angle = $angle }
        $x = [int]($px - 20*$scale)
        $y = [int]($py - 20*$scale)
        if ($lastX -ne $x -or $lastY -ne $y) {
            [VisualNative]::Place($marker, $x, $y, [int](40*$scale), [int](40*$scale))
            $lastX = $x
            $lastY = $y
        }
        if ($clock.ElapsedMilliseconds -ge $ping) {
            if ($message -eq 'PI-HUD-READY' -and !$r.preview -and $layers.Count -eq $windows.Count -and
                [VisualNative]::CaptureReady($layers.ToArray())) {
                $state.Write(8, [int]1)
            }
            [Console]::WriteLine($message)
            [Console]::Out.Flush()
            $message = '.'
            $ping = $clock.ElapsedMilliseconds + 250
        }
        [Threading.Thread]::Sleep(8)
    }
} finally {
    $state.Write(0, [int]0)
    if ($masked) { [void][VisualNative]::MagShowSystemCursor($true) }
    if ($magnifier) { [void][VisualNative]::MagUninitialize() }
    # A cancelled SSH worker may never get to its own finally block.
    if ($state.ReadInt32(4) -or $state.ReadInt32(16)) {
        [Threading.Thread]::Sleep(65)
        $release = $state.ReadInt32(4)
        if ($release -in 4,16,64) { [VisualNative]::mouse_event($release,0,0,0,[UIntPtr]::Zero) }
        $mods = $state.ReadInt32(16)
        foreach ($i in 2,1,0) {
            if ($mods -band (1 -shl $i)) { [VisualNative]::keybd_event((16+$i),0,2,[UIntPtr]::Zero) }
        }
    }
    $state.Dispose()
    $map.Dispose()
    foreach ($win in $windows) { $win.Close() }
}
