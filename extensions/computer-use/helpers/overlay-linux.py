"""Transient click-through GTK popups. Never grab input or replace cursor themes."""
import base64
import ctypes as c
import json
import math
import os
from pathlib import Path
import sys
import time

req = json.loads(base64.b64decode("__REQUEST__"))
os.environ.update(GDK_BACKEND="x11", GDK_SCALE="1", GDK_DPI_SCALE="1")
try:
    import cairo
    import gi
    gi.require_foreign("cairo")
    gi.require_version("Gtk", "3.0")
    gi.require_version("Gdk", "3.0")
    gi.require_version("GdkX11", "3.0")
    from gi.repository import Gtk, Gdk, GdkX11, GLib
except (ImportError, ValueError):
    sys.exit("Install GTK 3, PyGObject and python3-gi-cairo for the system Python")
if not Gtk.init_check()[0]:
    sys.exit("Cannot open the X11 display for control indicators")
display = Gdk.Display.get_default()
screen = Gdk.Screen.get_default()
rgba = screen.get_rgba_visual()
composite = screen.is_composited() and rgba is not None
pointer = display.get_default_seat().get_pointer()
windows = []


# Explicit X Shape input masks also work with non-compositing window managers.
class Rect(c.Structure):
    _fields_ = [("x", c.c_short), ("y", c.c_short), ("w", c.c_ushort), ("h", c.c_ushort)]
xlib = c.CDLL("libX11.so.6")
xlib.XOpenDisplay.restype = c.c_void_p
conn = c.c_void_p(xlib.XOpenDisplay(None))
if not conn:
    sys.exit("No X11 connection for shaped windows")
shape = c.CDLL("libXext.so.6").XShapeCombineRectangles
shape.argtypes = [c.c_void_p, c.c_ulong, c.c_int, c.c_int, c.c_int, c.POINTER(Rect), c.c_int, c.c_int, c.c_int]


if not req["preview"]:
    # Keep covered pixels current even without a separate compositing manager.
    try:
        compositor = c.CDLL("libXcomposite.so.1")
    except OSError:
        sys.exit("Install libXcomposite to exclude the control indicator from screenshots")
    major, minor = c.c_int(), c.c_int()
    if not compositor.XCompositeQueryVersion(conn, c.byref(major), c.byref(minor)) or (major.value, minor.value) < (0, 2):
        sys.exit("The control indicator requires XComposite 0.2 or later")
    if not composite:
        compositor.XCompositeRedirectSubwindows(conn, screen.get_root_window().get_xid(), 0)
        xlib.XSync(conn, 0)


def pass_through(native):
    display.sync()
    # ShapeInput=2, ShapeSet=0, no rectangles: even opaque pixels ignore input.
    shape(conn, native.get_xid(), 2, 0, 0, None, 0, 0, 0)
    xlib.XSync(conn, 0)


def pill(ctx, x, y, w, h, radius):
    for cx, cy, a in ((x+w-radius, y+radius, -90), (x+w-radius, y+h-radius, 0),
                      (x+radius, y+h-radius, 90), (x+radius, y+radius, 180)):
        ctx.arc(cx, cy, radius, math.radians(a), math.radians(a + 90))
    ctx.close_path()


def banner(ctx):
    pill(ctx, 0, 0, 224, 34, 17)
    ctx.set_source_rgba(0.125, 0.133, 0.188, 0.94)
    ctx.fill()
    ctx.set_source_rgb(0.64, 0.64, 1)
    ctx.arc(17, 17, 3.5, 0, math.tau)
    ctx.fill()
    ctx.set_source_rgb(0.29, 0.32, 0.4)
    ctx.rectangle(122, 10, 1, 14)
    ctx.fill()
    pill(ctx, 134, 8, 32, 18, 4)
    ctx.set_source_rgb(0.25, 0.27, 0.34)
    ctx.fill()
    for label, x, size in [("AI in control", 29, 13), ("Esc", 140, 12), ("to exit", 172, 12)]:
        ctx.select_font_face("Sans", cairo.FONT_SLANT_NORMAL, cairo.FONT_WEIGHT_NORMAL)
        ctx.set_font_size(size)
        ctx.set_source_rgb(0.94, 0.94, 1)
        ctx.move_to(x, 21.5)
        ctx.show_text(label)


def arrow(ctx):
    ctx.translate(20, 20)
    ctx.rotate(math.radians(position[2]))
    glow = cairo.RadialGradient(5.5, 5.5, 0, 5.5, 5.5, 12.5)
    glow.add_color_stop_rgba(0, 0.48, 0.46, 0.98, 0.25)
    glow.add_color_stop_rgba(1, 0.48, 0.46, 0.98, 0)
    ctx.set_source(glow)
    ctx.paint()
    ctx.move_to(0, 0)
    ctx.line_to(13.5, 5.5)
    ctx.line_to(8, 8)
    ctx.line_to(5.5, 13.5)
    ctx.close_path()
    ctx.set_source_rgb(0.35, 0.34, 0.79)
    ctx.fill_preserve()
    ctx.set_line_join(cairo.LINE_JOIN_ROUND)
    ctx.set_line_width(1.25)
    ctx.set_source_rgb(1, 1, 1)
    ctx.stroke()
    ctx.move_to(1.5, 1.5)
    ctx.line_to(12, 5.5)
    ctx.line_to(7.8, 7.3)
    ctx.close_path()
    ctx.set_source_rgb(0.56, 0.55, 1)
    ctx.fill()


def popup(x, y, w, h, draw, shaped=False):
    win = Gtk.Window(type=Gtk.WindowType.POPUP)
    win.set_title("Pi Computer Use HUD")
    win.set_accept_focus(False)
    win.set_focus_on_map(False)
    win.set_keep_above(True)
    win.set_resizable(False)
    win.set_app_paintable(True)
    win.set_default_size(w, h)
    win.set_size_request(w, h)
    win.resize(w, h)
    if composite:
        win.set_visual(rgba)
    win.move(x, y)
    win.realize()
    native = win.get_window()

    def paint(_, ctx):
        ctx.set_operator(cairo.OPERATOR_CLEAR)
        ctx.paint()
        ctx.set_operator(cairo.OPERATOR_OVER)
        draw(ctx)
        if shaped and not composite:
            # Shape the fallback window to the same vector path on X servers
            # without alpha compositing.
            region = cairo.Region()
            ctx.new_path()
            if draw == banner:
                pill(ctx, 0, 0, w, h, 17)
            else:
                ctx.move_to(0, 0)
                ctx.line_to(13.5, 5.5)
                ctx.line_to(8, 8)
                ctx.line_to(5.5, 13.5)
                ctx.close_path()
                ctx.set_line_width(1.25)
            for row in range(h):
                for col in range(w):
                    a, b = ctx.device_to_user(col + 0.5, row + 0.5)
                    if ctx.in_fill(a, b) or ctx.in_stroke(a, b):
                        region.union(cairo.RectangleInt(col, row, 1, 1))
            native.shape_combine_region(region, 0, 0)
        return True

    win.connect("draw", paint)
    pass_through(native)
    win.show_all()
    pass_through(native)
    windows.append(win)
    return win


def edge(x, y, w, h, coords):
    def paint(ctx):
        if composite:
            gradient = cairo.LinearGradient(*coords)
            for offset, alpha in [(0, 0.23), (0.38, 0.07), (1, 0)]:
                gradient.add_color_stop_rgba(offset, 0.52, 0.57, 0.97, alpha)
            ctx.set_source(gradient)
        else:
            ctx.set_source_rgb(0.35, 0.37, 0.55)
        ctx.paint()
    popup(x, y, w, h, paint)


size = 14 if composite else 1
for mon in req["monitors"]:
    x, y, w, h = (mon[k] for k in ("x", "y", "width", "height"))
    edge(x, y, w, size, (0, 0, 0, size))
    edge(x, y+h-size, w, size, (0, size, 0, 0))
    edge(x, y, size, h, (0, 0, size, 0))
    edge(x+w-size, y, size, h, (size, 0, 0, 0))
    popup(x+(w-224)//2, y+10, 224, 34, banner, True)


lease = Path("/tmp/pi-computer-" + req["lease"])
lease.mkdir(mode=0o700)
start = time.monotonic()
next_ping = start
escape = xlib.XKeysymToKeycode(conn, 0xff1b)
keys = c.create_string_buffer(32)
_, last_x, last_y = pointer.get_position()
position = last_x, last_y, 0
preview = req["preview"]
last_tick = start
last_move = start
angle = heading = 0.0
fixes = None
last_real = (last_x, last_y)
last_jump = 0.0
flight = None


def glide(x, y, now):
    global last_real, last_jump, flight
    if (x, y) != last_real:
        flight = None  # Physical input and drag samples take precedence.
        if math.hypot(x - last_real[0], y - last_real[1]) >= 8:
            try:
                tx, ty, stamp = (lease / "jump").read_text().split()
                stamp = float(stamp)
                if (int(tx), int(ty)) == (x, y) and stamp > last_jump and 0 <= now - stamp < 0.08:
                    last_jump = stamp
                    flight = (last_x, last_y, stamp)
            except (OSError, ValueError):
                pass
        last_real = (x, y)
    if flight:
        ox, oy, started = flight
        t = (now - started) / 0.08
        if t < 1:
            f = t * (2 - t)
            return round(ox + (x - ox) * f), round(oy + (y - oy) * f)
        flight = None
    return x, y


def follow(x, y, now):
    global last_x, last_y, last_tick, last_move, angle, heading
    dx, dy = x - last_x, y - last_y
    last_x, last_y = x, y
    if dx or dy:
        heading = math.degrees(math.atan2(dy, dx)) + 135
        last_move = now
    if now - last_move > 0.045:
        heading = 0
    # Rotate along the displayed path.
    diff = (heading - angle + 180) % 360 - 180
    angle += diff * (1 - math.exp(-(now - last_tick) / 0.03))
    angle = (angle + 180) % 360 - 180
    last_tick = now
    return x, y, round(angle)


def hide_native():
    global fixes
    if fixes is not None:
        return
    library = c.CDLL("libXfixes.so.3")
    major, minor = c.c_int(), c.c_int()
    if not library.XFixesQueryVersion(conn, c.byref(major), c.byref(minor)) or major.value < 4:
        raise RuntimeError("The control indicator requires XFixes 4 or later")
    library.XFixesHideCursor(conn, screen.get_root_window().get_xid())
    xlib.XSync(conn, 0)
    fixes = library


def tick():
    global next_ping, position, preview
    now = time.monotonic()
    try:
        if not lease.is_dir() or (lease / "stop").exists() or (req["preview"] and now - start > 12):
            Gtk.main_quit()
            return False
        xlib.XQueryKeymap(conn, keys)
        if escape and keys.raw[escape // 8] & (1 << (escape % 8)) and not (lease / "sending-escape").exists():
            print("PI-HUD-ESC", flush=True)
            Gtk.main_quit()
            return False
        if now >= next_ping:
            if time.time() - lease.stat().st_mtime > 35:
                Gtk.main_quit()
                return False
            display.sync()
            print("PI-HUD-READY" if next_ping == start else ".", flush=True)
            next_ping = now + 0.25
        _, px, py = pointer.get_position()
        if preview and (px, py) != (last_x, last_y):
            hide_native()
            preview = False
        if preview:
            frame = req["path"][int((now - start) * 60) % len(req["path"])]
            new = frame["x"], frame["y"], frame["angle"]
        else:
            new = follow(*glide(px, py, now), now)
        if new != position:
            position = new
            cursor.move(position[0] - 20, position[1] - 20)
            cursor.queue_draw()
    except FileNotFoundError:
        return True
    except (OSError, RuntimeError) as error:
        print(error, file=sys.stderr)
        Gtk.main_quit()
        return False
    return True


try:
    cursor = popup(position[0] - 20, position[1] - 20, 40, 40, arrow, True)
    (lease / "layers").write_text(json.dumps([win.get_window().get_xid() for win in windows]))
    if not preview:
        hide_native()
    GLib.timeout_add(8, tick)
    Gtk.main()
finally:
    if fixes is not None:
        fixes.XFixesShowCursor(conn, screen.get_root_window().get_xid())
    xlib.XCloseDisplay(conn)
    for name in ("layers", "sending-escape", "jump"):
        (lease / name).unlink(missing_ok=True)
    if (lease / "stop").is_dir():
        (lease / "stop").rmdir()
    lease.rmdir()
