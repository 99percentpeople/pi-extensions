"""X11 desktop helper: one-shot or a private session pipe."""
import io
import base64
import ctypes as c
from pathlib import Path
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import time

req = json.loads(base64.b64decode("__REQUEST__"))
os.environ["LC_ALL"] = "C.UTF-8"


def run(*args):
    result = subprocess.run([str(arg) for arg in args], capture_output=True, timeout=12)
    if result.returncode:
        raise RuntimeError(result.stderr.decode(errors="replace")[:300].strip() or args[0] + " failed")
    return result.stdout


def text(*args):
    return run(*args).decode(errors="replace")


def window(wid):
    info = text("xwininfo", "-id", wid)
    if "IsViewable" not in info:
        raise ValueError("Window is no longer visible")
    def field(key):
        return int(re.search(key + r":\s+(-?\d+)", info)[1])
    title = re.search(r'Window id: \S+ "(.*)"', info)
    return dict(id=wid, title=title[1][:240] if title else "",
                x=field("Absolute upper-left X"), y=field("Absolute upper-left Y"),
                width=field("Width"), height=field("Height"))


def windows():
    raw = text("xprop", "-root", "_NET_CLIENT_LIST_STACKING")
    ids = re.findall(r"0x[0-9a-fA-F]+", raw)[::-1]
    if not ids:
        ids = re.findall(r'^\s+(0x[0-9a-fA-F]+) "', text("xwininfo", "-root", "-tree"), re.M)
    result = []
    for wid in ids[:150]:
        try:
            item = window(wid)
            if item["title"] != "Pi Computer Use HUD":
                result.append(item)
        except (RuntimeError, ValueError, TypeError):
            pass  # A window may close while enumerating.
    return result


def cursor():
    fields = dict(re.findall(r"([XY])=(-?\d+)", text("xdotool", "getmouselocation", "--shell")))
    return dict(x=int(fields["X"]), y=int(fields["Y"]))


def focus():
    child = int(text("xdotool", "getwindowfocus", "-f"))
    if child <= 1:
        raise RuntimeError("No focused X11 window")
    owner = hex(int(text("xdotool", "getwindowfocus")))
    return dict(window=window(owner), focusId="x11:%s:%x" % (owner, child))


lease = None
con = None


def live():
    if lease and (not lease.is_dir() or (lease / "stop").exists()):
        raise RuntimeError("Computer control stopped")


def check_focus(expected):
    live()
    if focus()["focusId"] != expected:
        raise RuntimeError("Focus changed. Check the target before continuing.")


def remap(entries):
    lines = "".join("keycode %d = %s\n" % row for row in entries)
    result = subprocess.run(["xmodmap", "-"], input=lines.encode("ascii"), capture_output=True, timeout=3)
    if result.returncode:
        raise RuntimeError("X11 could not update temporary Unicode mappings")


def type_text(value, expected, delay):
    # xdotool normally reuses one scratch keycode. Browsers may resolve that
    # key after its mapping has already changed. Keep distinct unused slots
    # stable for a short batch and restore them before the next batch.
    slots = []
    if not value.isascii():
        if not shutil.which("xmodmap"):
            raise RuntimeError("Install xmodmap for Unicode keyboard input")
        rows = text("xmodmap", "-pke")
        slots = [int(k) for k in re.findall(r"^keycode +(\d+) *= *$", rows, re.M)]
        if not slots:
            raise RuntimeError("No unused X11 keycodes for Unicode input")
    while value:
        codes = {}
        size = 0
        # Bound time to the next focus/stop check even for slow typing.
        batch = max(1, min(32, 200 // max(1, delay)))
        for char in value[:batch]:
            if not char.isascii() and char not in codes:
                if len(codes) == len(slots):
                    break
                codes[char] = slots[len(codes)]
            size += 1
        check_focus(expected)
        try:
            if codes:
                remap((code, "U%04X" % ord(char)) for char, code in codes.items())
                check_focus(expected)
            result = subprocess.run(["xdotool", "type", "--delay", str(delay if batch > 1 else 0), "--file", "-"],
                                    input=value[:size].encode("utf-8"), capture_output=True, timeout=5)
            if result.returncode or result.stderr:
                raise RuntimeError("X11 text input failed. Check the field before retrying.")
            if codes:
                time.sleep(0.05)
        finally:
            if codes:
                remap((code, "") for code in codes.values())
        value = value[size:]
        if batch == 1 and value:
            wait_until(time.monotonic() + delay / 1000)


def keyboard(step):
    current = focus()
    expected = step.get("focusId", current["focusId"])
    if "guard" in req and current["window"]["id"] != req["guard"]["id"]:
        raise RuntimeError("Focus changed. Run focus again.")
    if step["action"] == "key":
        check_focus(expected)
        chord = step["chord"]["x11"]
        # XTEST synthesizes a real key state. Don't interpret our own short
        # Escape press as a request from the operator to end control.
        synthetic = lease / "sending-escape" if lease and chord.endswith("Escape") else None
        if synthetic:
            synthetic.touch()
        try:
            run("xdotool", "key", "--delay", 12, chord)
        finally:
            if synthetic:
                synthetic.unlink(missing_ok=True)
    else:
        delay = step.get("typeDelayMs", 6)
        for i, line in enumerate(step["text"].split("\n")):
            if i:
                check_focus(expected)
                run("xdotool", "key", "--delay", 12, "Return")
                wait_until(time.monotonic() + max(50, delay) / 1000)
            if line:
                type_text(line, expected, delay)
    return dict(sent=True)


def check_display():
    if os.getenv("XDG_SESSION_TYPE") == "wayland" or os.getenv("WAYLAND_DISPLAY"):
        raise RuntimeError("Native Wayland is unsupported. Use an X11 session (XWayland cannot control the full desktop).")
    if req.get("remote") and os.getenv("DISPLAY", "").startswith(("localhost:", "127.0.0.1:", "[::1]:")):
        raise RuntimeError("Refusing a forwarded X11 display. Use the remote desktop session.")
    if not os.getenv("DISPLAY"):
        raise RuntimeError("No DISPLAY. Run in an authenticated X11 desktop session.")


def has_gdk():
    # Only load GDK itself for a root capture, never during a passive probe.
    try:
        import gi
        gi.require_version("Gdk", "3.0")
        return True
    except (ImportError, ValueError):
        return False


def capture_root(x, y, width, height):
    if has_gdk():
        # Match the physical coordinates used by XRandR and XTEST even on
        # mixed Wayland/X11 hosts. This only affects the helper process.
        os.environ["GDK_BACKEND"] = "x11"
        os.environ["GDK_SCALE"] = "1"
        from gi.repository import Gdk
        window = Gdk.get_default_root_window()
        if not window or window.get_scale_factor() != 1:
            raise RuntimeError("Cannot access X11 root in pixel coordinates")
        pixels = Gdk.pixbuf_get_from_window(window, x, y, width, height)
        if not pixels or pixels.get_width() != width or pixels.get_height() != height:
            raise RuntimeError("Cannot capture the requested X11 region")
        ok, png = pixels.save_to_bufferv("png", ["compression"], ["3"])
        if not ok:
            raise RuntimeError("Cannot encode X11 screenshot")
        return png
    # Compatibility for minimal installations with the indicator disabled.
    rect = "%dx%d%+d%+d" % (width, height, x, y)
    return run("import", "-silent", "-window", "root", "-crop", rect, "+repage", "png:-")


def status():
    if not shutil.which("xrandr"):
        raise RuntimeError("Missing xrandr. Install XRandR tools (x11-xserver-utils on Debian/Ubuntu) on the desktop host.")
    monitors = []
    for line in text("xrandr", "--listmonitors").splitlines()[1:]:
        match = re.search(r"^\s*(\d+):\s+(\S+)\s+(\d+)(?:/\d+)?x(\d+)(?:/\d+)?([+-]\d+)([+-]\d+)", line)
        if match:
            mid, name, w, h, x, y = match.groups()
            monitors.append(dict(id=mid, primary="*" in name, width=int(w), height=int(h), x=int(x), y=int(y)))
    if not monitors:
        raise RuntimeError("xrandr found no active monitors")
    if not any(m["primary"] for m in monitors):
        monitors[0]["primary"] = True
    missing = [tool for tool in ("xdotool", "xprop", "xwininfo") if not shutil.which(tool)]
    notes = ["Missing: " + ", ".join(missing)] if missing else []
    capture = has_gdk() or bool(shutil.which("import"))
    if not capture:
        notes.append("Install GDK 3 with PyGObject or ImageMagick for capture")
    mouse = "xdotool" not in missing
    if mouse:
        try:
            connect_pointer()
        except (OSError, RuntimeError) as exc:
            notes.append("XTEST unavailable: " + str(exc))
            mouse = False
    listing = "xprop" not in missing and "xwininfo" not in missing
    can_focus = "xdotool" not in missing and "xwininfo" not in missing
    if mouse and can_focus and not shutil.which("xmodmap"):
        notes.append("Install xmodmap for Unicode keyboard input")
    result = dict(monitors=monitors, mouse=mouse, keyboard=mouse and can_focus,
                  focusAvailable=can_focus, capture=capture,
                  listWindows=listing, uia=False, notes=notes)
    if mouse:
        result["cursor"] = cursor()
    if req["action"] == "windows" and listing:
        result["windows"] = windows()
    if req["action"] == "focus" and can_focus:
        result["focused"] = focus()
    return result


def connect_pointer():
    global lib, con, root, xtest
    if con:
        return
    xtest = c.CDLL("libXtst.so.6")
    lib = c.CDLL("libX11.so.6")
    lib.XOpenDisplay.restype = c.c_void_p
    lib.XDefaultRootWindow.restype = c.c_ulong
    con = c.c_void_p(lib.XOpenDisplay(None))
    if not con:
        raise RuntimeError("Cannot open X11 display")
    outputs = [c.c_int() for _ in range(4)]
    if not xtest.XTestQueryExtension(con, *(c.byref(value) for value in outputs)):
        lib.XCloseDisplay(con)
        con = None
        raise RuntimeError("X server does not support XTEST")
    root = lib.XDefaultRootWindow(con)


def child_at(x, y, dest):
    child, cx, cy = c.c_ulong(), c.c_int(), c.c_int()
    if not lib.XTranslateCoordinates(con, root, dest, x, y, c.byref(cx), c.byref(cy), c.byref(child)):
        raise RuntimeError("Cannot resolve X window")
    return child.value, cx.value, cy.value


def check_target(x, y, expected):
    # Descend through window-manager frames and child controls. A covered
    # target will not occur anywhere in the hit-tested ancestry.
    wid = root
    while True:
        child, _, _ = child_at(x, y, wid)
        if not child:
            raise RuntimeError("Target window is covered. Observe again.")
        wid = child
        if wid == expected:
            return


def move(x, y):
    live()
    if not xtest.XTestFakeMotionEvent(con, -1, x, y, c.c_ulong(0)):
        raise RuntimeError("Cannot move the system pointer")
    lib.XFlush(con)


def wait_until(deadline):
    while True:
        live()
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            return
        time.sleep(min(remaining, 0.02))


def animate(frames, x, y, duration=None):
    if frames or duration:
        pos = cursor()
        dx, dy = x - pos["x"], y - pos["y"]
        start = time.monotonic()
        if duration or dx * dx + dy * dy >= 64:
            for i, step in enumerate(frames, 1):
                if duration:
                    wait_until(start + i * duration / (len(frames) + 1) / 1000)
                px, py = round(pos["x"] + step * dx), round(pos["y"] + step * dy)
                if any(m["x"] <= px < m["x"] + m["width"] and m["y"] <= py < m["y"] + m["height"]
                       for m in req["monitors"]):
                    move(px, py)
                if not duration:
                    wait_until(start + i / 60)
            if duration:
                wait_until(start + duration / 1000)
    move(x, y)
    lib.XSync(con, 0)


def press(button, down):
    if not xtest.XTestFakeButtonEvent(con, button, int(down), c.c_ulong(0)):
        raise RuntimeError("Cannot send mouse button input")
    lib.XSync(con, 0)


def modifiers_down(names, owned):
    # Query first, so a user-held modifier is never claimed or released.
    state = c.create_string_buffer(32)
    lib.XQueryKeymap(con, state)
    mapping = {"shift": 0xffe1, "ctrl": 0xffe3, "alt": 0xffe9}
    for sym in [0xffe1, 0xffe2, 0xffe3, 0xffe4, 0xffe9, 0xffea, 0xffeb, 0xffec]:
        code = lib.XKeysymToKeycode(con, c.c_ulong(sym))
        if code and state.raw[code // 8] & (1 << (code % 8)):
            raise RuntimeError("Release held modifiers before input")
    for name in names:
        live()
        code = lib.XKeysymToKeycode(con, c.c_ulong(mapping[name]))
        if not code:
            raise RuntimeError("Modifier unavailable on this X11 keyboard")
        owned.append(code)
        if not xtest.XTestFakeKeyEvent(con, code, 1, c.c_ulong(0)):
            raise RuntimeError("Cannot press modifier")
    lib.XSync(con, 0)


def modifiers_up(owned):
    failed = False
    while owned:
        if not xtest.XTestFakeKeyEvent(con, owned.pop(), 0, c.c_ulong(0)):
            failed = True
    lib.XSync(con, 0)
    if failed:
        raise RuntimeError("Cannot release modifier")


def pointer_step(step, held, owned):
    action = step["action"]
    if action == "mouseup":
        press(held, False)
        return None
    if "x" in step:
        x, y = step["x"], step["y"]
        if lease and not held and not step.get("motion") and not step.get("durationMs"):
            # Optional visual hint only. Never wait for an acknowledgement.
            try:
                (lease / "jump").write_text(f"{x} {y} {time.monotonic()}")
            except OSError:
                pass
        animate(step.get("motion"), x, y, step.get("durationMs"))
    else:
        pos = cursor()
        x, y = pos["x"], pos["y"]
    guard = req.get("guard")
    if guard and not held:
        if window(guard["id"]) != guard:
            raise RuntimeError("Window changed. Observe again.")
        check_target(x, y, int(guard["id"], 0))
    if action == "move":
        return held
    if step.get("modifiers"):
        modifiers_down(step["modifiers"], owned)
        if guard:
            check_target(x, y, int(guard["id"], 0))
    button = {"left": 1, "middle": 2, "right": 3}[step["button"]]
    if action == "mousedown":
        move(x, y)
        return button
    count = step["count"]
    if action == "scroll":
        button = 5 if step["delta"] > 0 else 4
        count = abs(step["delta"])
    for n in range(count):
        if n:
            time.sleep(0.02 if action == "scroll" else 0.08)
            if guard:
                check_target(x, y, int(guard["id"], 0))
        move(x, y)
        try:
            press(button, True)
            wait_until(time.monotonic() + step.get("holdMs", 16) / 1000)
        finally:
            press(button, False)
    return None


def inputs(steps):
    if any(step["action"] not in ("key", "type", "wait") for step in steps):
        connect_pointer()
    held = None
    owned = []
    try:
        for i, step in enumerate(steps, 1):
            live()
            if step["action"] == "wait":
                wait_until(time.monotonic() + step["ms"] / 1000)
            elif step["action"] in ("type", "key"):
                keyboard(step)
            else:
                held = pointer_step(step, held, owned)
                if not held and owned:
                    modifiers_up(owned)
                if step["action"] == "mousedown":
                    live()
                    press(held, True)
        return dict(completed=len(steps), cursor=cursor())
    except Exception as exc:
        if "steps" in req:
            raise RuntimeError("Step %d: %s" % (i, exc)) from exc
        raise
    finally:
        try:
            if held:
                press(held, False)
        finally:
            if owned:
                modifiers_up(owned)


def cancel(*_):
    raise SystemExit("Computer input cancelled")


def main():
    action = req["action"]
    check_display()
    if action in ("status", "windows", "focus"):
        return status()
    signal.signal(signal.SIGTERM, cancel)
    signal.signal(signal.SIGHUP, cancel)
    if action in ("type", "key"):
        return keyboard(req)
    if "guard" in req and window(req["guard"]["id"]) != req["guard"]:
        raise RuntimeError("Window changed. Observe again.")
    if action == "screenshot":
        x, y = req["x"], req["y"]
        if lease:
            live()
            excluded = set(json.loads((lease / "layers").read_text()))
            image = capture_layers(x, y, req["width"], req["height"], excluded, live)
            live()
            output = io.BytesIO()
            image.write_to_png(output)
            return output.getvalue()
        return capture_root(x, y, req["width"], req["height"])
    return inputs(req.get("steps", [req]))


def respond():
    global lease
    lease = Path("/tmp/pi-computer-" + req["lease"]) if req.get("lease") else None
    result = main()
    data = result if isinstance(result, bytes) else json.dumps(result).encode()
    if serving:
        sys.stdout.buffer.write(b"PI1 %d\n" % len(data))
    sys.stdout.buffer.write(data)
    sys.stdout.buffer.flush()


serving = req["action"] == "serve"
try:
    if serving:
        print("PI1 0", flush=True)
        features = req.get("features")
        for line in sys.stdin.buffer:
            req = json.loads(base64.b64decode(line))
            try:
                respond()
            except (RuntimeError, ValueError) as exc:
                # Only recover guard failures after inputs() released any button.
                if not features or not any(reason in str(exc) for reason in
                        ("Target window is covered", "Window changed", "Focus changed", "Window is no longer visible")):
                    raise
                message = ("!" + str(exc)).encode()
                sys.stdout.buffer.write(b"PI1 %d\n" % len(message) + message)
                sys.stdout.buffer.flush()
    else:
        respond()
except Exception as exc:
    sys.exit(str(exc))
finally:
    if con:
        lib.XCloseDisplay(con)
