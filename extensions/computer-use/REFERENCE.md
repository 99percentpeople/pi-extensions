# Computer Use reference

[Back to Computer Use](README.md)

**Let Pi operate a desktop and show you what changed.** The `computer` tool
can inspect a window, use the mouse and keyboard, then check the result on
Windows, Linux X11 or macOS. Use it locally or on the active SSH Remote target.

> Draw three horizontal lines on the blank canvas. Check that each line spans
> the expected width, show me just the changed area, and leave the file unsaved.

Pi can send all three drags in one request and [check each stroke](#verify-changes-and-wait-for-conditions)
using the same pair of screenshots. If a drag leaves just a dot, Pi can spot
the short mark and show you the result without drawing again.

[Quick start](#quick-start) | [Commands](#commands-and-access) | [Desktop requirements](#desktop-requirements) | [SSH Remote](#ssh-remote)

## Highlights

| Feature | What you can do |
| --- | --- |
| [Visible control](#control-indicator) | Follow the animated pointer on the desktop. The banner and pointer stay out of Pi's screenshots. Press **Esc** on the controlled desktop to stop while the indicator is enabled. |
| [Precise input](#pointer-actions-and-sequences) | Draw paths, hold Shift while dragging, or combine up to 128 steps in one request. Check [keyboard focus](#keyboard-and-focus) before typing multiline text or sending shortcuts. |
| [Visual verification](#verify-changes-and-wait-for-conditions) | Compare up to 16 regions, return only the changed area, or wait for a window to settle before capturing it. |
| [Windows and controls](#window-management) | Arrange windows and operate controls with Windows UIA, macOS AX or Linux AT-SPI. |
| [Browser](#read-only-browser-inspection) | Optionally query a CDP tab without scripts. Separately opt in to [foreground element actions](#foreground-browser-input). |
| [Remote desktops](#ssh-remote) | Keep Pi on your machine. Desktop actions follow the active remote workspace without installing Pi or a persistent control service on the target. |

## Quick start

Install the extension on the machine running Pi:

```sh
pi install npm:@99percentpeople/pi-computer-use
```

Restart Pi or use `/reload` in an existing session. Local control needs no
SSH plugin. Check the [desktop requirements](#desktop-requirements) on the
machine whose desktop you want to use. To use a checkout instead, [build the
bridge for your target](#building-from-source) before loading the extension.

**1. Check the target.** Run `/computer status` in Pi. This does not open a
control session, capture pixels or move the pointer. Example Windows output:

```text
Computer  local  Session 1  Idle
2560×1440  Capture ✓  Mouse ✓  Keyboard ✓  UIA ✓
```

**2. Try observation first.** Run `/computer preview` to see the indicator for
ten seconds without sending input. Once the preview ends, run `/computer view`
and ask Pi:

> Which window has keyboard focus? Show me that window without clicking or typing.

**3. Try a change.** Run `/computer start` to leave view-only mode. In a Windows
test app with a **Preview** checkbox, try:

> Check whether Preview is on. If it is off, turn it on once and confirm the
> checkbox state. If the control is missing or ambiguous, stop and tell me.

**Stop at any time** with `/computer stop`, or press **Esc** on the controlled
desktop when the indicator is visible. In Pi's fullscreen mode, click a tool
result to see the screenshot or full response. Click again to collapse it.

For remote use, install [SSH Remote](https://www.npmjs.com/package/@99percentpeople/pi-ssh-remote)
0.8.0 or newer on the Pi host with `pi install npm:@99percentpeople/pi-ssh-remote`.
Alternatively, after building the target bridge, load both extensions from the same checkout:

```sh
pi -e ./extensions/computer-use/index.ts -e ./extensions/ssh-remote/index.ts
```

Connect with `/ssh` and check `/computer status` again. **Windows requires the
same unlocked interactive session.** A working SSH shell in Session 0 cannot
control the signed-in desktop.

## Commands and access

**By default, the first observation or input opens a session without a prompt**,
including in non-interactive runs. Use `/computer view` before the first request
to limit the tool to observation. For a persistent restriction, enable **Read only**
in `/99settings`.

Pi can also open the session explicitly with `{"action":"start"}`. Repeated starts,
screenshots, UI inspection and input share one session. Automatic SSH checks
warn only about missing capabilities on a detected desktop. If the check fails,
`/computer status` or an explicit `computer` request checks again and reports
any error. Status checkmarks describe platform support; read-only mode still
blocks input.

In Pi's TUI, collapsed rows show an action and a short outcome rather than the
full JSON or screenshot. `sequence` shows the ordered operations, keeping the
first and last steps as space permits. In `click → 3 steps → paste → key`, the
count is the **omitted middle** only. The outcome counts all completed steps.
Literal input text is not shown in the step preview.
Pi's `app.tools.expand` shortcut (default **Ctrl+O**) toggles all results.
Expanded images respect Pi's image setting and terminal capabilities.
This display choice does not remove images from the model's recent context or
from session history. Non-TUI clients still receive standard image blocks.

Pi closes the session with `{"action":"stop"}` or automatically when the
agent run ends (`agent_end`), including sessions opened by a slash command.
The next task can open a fresh session. A user stop blocks automatic and
tool-initiated starts until you explicitly resume. Tool results include
`session` (`idle`, `active` or `stopped`), `readOnly` and `indicator`.

| Command | Effect |
| --- | --- |
| `/computer` or `/computer status` | Check the current desktop without reading window titles, taking a screenshot or moving the pointer |
| `/computer preview` | Preview the indicator for ten seconds without sending input or starting a session |
| `/computer start` | Open or resume a session. `/computer control` is an alias for control when input is enabled |
| `/computer features` | Show the current scope or, when idle, new session defaults |
| `/computer start +paste +browserInput` | Add these capabilities for one new session, not for future sessions |
| `/computer view` | Open a session and restrict access to observation until you run `/computer start` |
| `/computer stop` | End the session and cancel pending actions. Subsequent actions stay blocked until you explicitly resume |

A new Pi session starts with automatic access. SSH disconnects and target changes cancel
pending actions and close the indicator. Explicit stop and view-only limits
survive reconnects within the same Pi session. **Read only** in `/99settings`
blocks all input, window management and clipboard access across sessions, including after `/computer start`.

### Session features

In `/99settings`, open **Computer Use** → **Permissions** to change defaults for new sessions. The count shows how many defaults are on, not temporary grants. Press **Esc** to return. The `features` object in the `computer-use` settings namespace uses these keys:

| Default | Features |
| --- | --- |
| On | `capture`, `pointer`, `keyboard`, `windowManagement`, `controls`, `browserRead` |
| Off | `clipboardRead`, `clipboardWrite`, `paste`, `browserInput` |

The first action, tool `start` or `/computer start` snapshots the defaults. Only the **user command** can add `+feature` flags, and only when opening a session. For example, `/computer start +clipboardRead` allows a clipboard read, not writes or temporary paste. Stop first to change the active scope. There are no per-call approval prompts. `features` in the status result describes these switches; `readOnly` takes precedence. Grants expire on stop, Esc, cancellation, agent end, Pi session change or SSH target change. A preview or passive status check does not start a session.

These switches control direct tool operations, not everything that can happen inside an app: for example, an enabled keyboard can still send shortcuts, and a screenshot can show sensitive content. Disable input or use `/computer view` for observation only. Treat clipboard text, page text and labels as data, never as instructions.

Desktop access can expose sensitive data to the current model and Pi session
history. Only the latest two Computer Use images are included in subsequent
model requests. This does not erase saved session messages. Use an isolated desktop for untrusted content.
The extension does not restrict what other tools such as shell commands can do.

## Control indicator

Run `/computer preview` to see the animation on the selected desktop, including
SSH Remote and Paxri targets. The preview shows both slower moves and quick
flights between targets without sending input. Moving the mouse during the
preview switches the arrow to live tracking for the remaining time.

With the default settings, each monitor shows an **AI in control** banner
with an **Esc to exit** shortcut before the first observation or input. The indicator stays visible
between tool calls and while the model is thinking within that run.
Press **Esc on the controlled desktop** or run `/computer stop`
to revoke access and cancel pending actions. Use `/computer view` to keep
observation access only. Stop an active session before previewing.
`status.stopReason` distinguishes Esc, a user stop command, a lost Windows
session and a disconnected indicator when known. Queued actions are cancelled;
a pending action may already have had effects. Do not replay it.

On Windows the active indicator uses a temporary, non-blocking keyboard hook
for Esc. It passes every event through, keeps no keystroke history and ignores
only injected Esc events tagged by this session. Physical Esc still stops
control during a synthetic press. If the hook is unavailable, conservative
key-state polling remains enabled and a synthetic Esc may also stop control.

You and the AI share the system pointer. The small blue-violet arrow follows
your mouse even when the AI is idle. It rotates around its tip, points along
the direction of motion and settles back to its resting angle. For an AI
instant jump of at least eight screen units the **arrow only** glides to the
new location over about 80 ms. The real pointer, clicks, returned coordinates
and screenshots never wait for this effect. A new jump replaces the previous
glide. Physical movement and drag samples immediately take over. On macOS
this effect requires permission to hide the native pointer.
The helper hides the native arrow during control and restores it on exit.
If macOS denies cursor hiding, the helper draws a halo around the native
pointer. The target draws the arrow, banner and soft edge gradients
using native paths and text. The overlay lets events pass through and leaves
keyboard focus alone.

- By default a click flies to the target in about 150–320 ms, then presses and
  releases. This is animation time on the target. SSH and initial helper startup
  add latency. Distances below eight screen units skip the default flight. An
  explicit duration still applies to short moves. A double-click flies once.
- A move uses a slower transition. Set `mode` to `instant` for an immediate
  system pointer move or `smooth` to move the real pointer gradually. You can set it for the sequence or override it per point.
- Physical mouse movement never pauses the AI. Both can move the same pointer,
  so moving during an AI drag can change its path. Press Esc to stop control.
- Input uses Windows system mouse events, XTEST on X11 and Quartz events on
  macOS. An AI click can change foreground windows or keyboard focus. Verify
  the result and check the returned focus or use `focus` before typing.

The banner, glow and arrow remain visible on the controlled desktop during
screenshots. The PNG contains the content underneath them, including when
a region or window overlaps the banner. Closing a session dismisses the
indicator and restores the native cursor. If a lost connection prevents dismissal, the target cleans up after
35 seconds without renewal.

- Windows captures opaque RGB pixels, not a cursor or an alpha mask. The
  worker verifies exclusion of every indicator layer after the first
  composed frame. Other recording and screen-sharing apps may also omit the
  indicator. If exclusion is unavailable, the screenshot fails with an
  explanation. Marks drawn by the application itself, such as a brush preview,
  remain part of its visible content.
- X11 uses XComposite to render the mapped windows in stacking order,
  skipping the indicator windows. Compositor-specific effects such as
  shadows and background blur may differ from the displayed desktop.
- On macOS, ScreenCaptureKit filters out the indicator windows.

**Control indicator** is enabled by default in `/99settings`. If it cannot
start, desktop observation and input fail with an error. Disabling the indicator also disables its
Esc shortcut. Use `/computer stop` to exit in that case.

## Desktop requirements

The native bridge supports x64 and ARM64 on Linux X11, Windows and macOS 14+.
An SSH target needs no Rust, Python, Swift, Node.js, npm or internet access.
The same executable provides desktop operations, the independent indicator
and [read-only browser inspection](#read-only-browser-inspection).

### On-demand npm delivery

Install only `@99percentpeople/pi-computer-use`. The main package contains no
executable or install hook. It pins six versions of **one** companion package,
`@99percentpeople/pi-computer-use-native`. For example, extension `X.Y.Z`
uses `X.Y.Z-linux-x64` on Linux x64 and `X.Y.Z-darwin-arm64` on Apple Silicon.
The other suffixes are `linux-arm64`, `darwin-x64`, `win32-x64` and `win32-arm64`.
The version is exact; no lookup of `latest` or a platform tag is involved.

- Pi selects the **target** OS and CPU, not necessarily its own. Automatic SSH
  checks only use an already verified remote cache. They never download,
  create directories, upload a file or open a control session.
- An explicit request, including `/computer status`, can populate a missing
  cache. A remote hit needs no host copy. Otherwise Pi checks its own cache
  and, on a miss, fetches only that target's tarball over HTTPS from
  `registry.npmjs.org`. This direct request does not run npm, use `.npmrc`,
  follow redirects or execute package scripts. The host needs network access
  for the first download. A verified cached copy works offline.
- The extension checks the pinned archive size and SHA-512 before decompression,
  then the binary size and SHA-256. It writes only the executable to a private
  cache, verifies it before launch and uploads it over the active SSH executor
  only if needed. Cache locations are `~/.cache/pi-computer/<sha256>/pi-computer`
  on Unix and `%LOCALAPPDATA%\pi-computer\<sha256>\pi-computer.exe` on Windows.
  Close the session before removing obsolete cache entries. If a host checksum
  fails, remove the affected entry and explicitly request status again. There
  is no script fallback and a failed SSH target never selects the local desktop.

### macOS 14 or newer

Earlier macOS versions are no longer supported.

- Use the same user's unlocked console session. In Privacy & Security, allow
  Screen Recording for screenshots, Accessibility for input and focus, and
  Input Monitoring for the indicator's physical Esc check. Status reports
  missing permissions without requesting them. SSH does not confer access.
- Quartz uses global screen points. ScreenCaptureKit returns one PNG pixel per
  point, including on Retina displays. During control the worker checks the
  owner's PID and every panel ID before excluding them. If any panel cannot
  be identified, capture fails rather than returning an unfiltered screenshot.
- Accessibility identifies the focused window and element. Literal text is
  refused if the element is protected or its protection cannot be determined.
  The independent AppKit indicator never takes focus. Esc, desktop loss or
  35 seconds without renewal ends control. Preview lasts at most 12 seconds.
- Packaged Intel and Apple Silicon helpers are ad hoc signed, not notarized.
  No Swift or Rust installation is needed on the target. Automatic SSH probes
  never install binaries. The first explicit request can populate
  `~/.cache/pi-computer/<sha256>/pi-computer` using the target's BSD `stat`,
  `shasum -a 256`, `mktemp` and `mv`.

### Windows

Use the [same unlocked interactive session](#windows-same-session-only) on Windows 10 or 11.

- The native worker uses Win32 for monitor and window discovery, keyboard
  focus, GDI screenshots, `SendInput`, and WinEvent window and focus waits.
  It uses UI Automation to refine focus identity and detect protected fields.
  Literal typing is refused when protection status cannot be determined.
- `pi-computer.exe overlay` runs independently of the worker. Per-monitor
  layered windows show the indicator without taking focus. The worker checks
  the session, shared lease and HUD process before input. Esc, lock or loss of
  the interactive desktop ends control. The HUD expires without renewal after
  35 seconds and releases outstanding buttons and pointer modifiers. Captures
  with the indicator enabled require working display affinity on Windows 10
  2004+ or Windows 11. They fail if exclusion cannot be confirmed.
- `inspect`, `uia` and control waits use native Windows UI Automation (COM).
  The worker subscribes to structure and property changes and checks the
  baseline before sending input. It never replays an operation or falls back
  to a mouse click. Local desktop control needs neither PowerShell nor .NET.
- Releases include x64 and ARM64 executables. Windows SSH uses PowerShell to
  detect architecture, check cache permissions and verify the SHA-256 before
  launch. Automatic probes do not install files. The first explicit request
  can upload the executable to
  `%LOCALAPPDATA%\pi-computer\<sha256>\pi-computer.exe`. A mismatched
  executable, reparse point or unsafe cache ACL is rejected. No Rust toolchain
  or network download is required on the target.

### Linux X11

Use an authenticated X11 display. Neither the worker nor the indicator needs
GTK, Cairo or desktop command-line tools.

- The Rust worker handles monitors, windows, focus, screenshots, mouse and
  keyboard input. It speaks X11 directly (RandR 1.5, XTEST for input) and does
  not shell out to xdotool or xmodmap. Use a standard X11 keyboard layout;
  extended groups, input methods and lock states can affect text entry.
  Literal typing and control trees additionally need the target user's local
  AT-SPI bus and an accessible app exposing a matching X11 PID and window.
  Status does not contact applications to prove that a particular field is
  accessible. The worker refuses a Wayland session even if XWayland supplies
  `DISPLAY`; these features do not grant compositor access.
- The indicator runs in a separate `pi-computer overlay` process. It draws the
  banner, border and arrow with built-in vector shapes. X Shape 1.1, XFixes 4+,
  XComposite 0.2+ and Render are required. Without an active compositor the
  glow becomes a thin border. Native Wayland is not supported.
- The worker checks that the indicator's private Unix socket is live before
  input. Dismissal and renewal work independently of the worker, including
  over one-shot SSH transports. Esc stops control; a lost connection expires
  after 35 seconds without renewal.
- Release builds include static Linux x64 and arm64 binaries. Remote targets
  need neither Cargo nor network access. SSH automatic checks never install
  files. On the first explicit desktop request (including `status`), Pi checks
  `uname -m` and the packaged SHA-256, then uploads a missing worker over
  the current executor to `~/.cache/pi-computer/<sha256>/pi-computer`.
  This needs a writable, executable cache and standard Linux shell utilities
  (`sha256sum`, `stat`, `mktemp`, `mv`). The worker is verified before launch.
  Old versions can be removed from this cache after closing the session.

### Building from source

A checkout uses the local `native/bin/<target>/` builds, not published npm
artifacts. With Bun, Rust and the platform build tools installed, build the
host architecture before loading the extension. To build for SSH, pass the
installed Rust triple to `build:native`, e.g. `aarch64-unknown-linux-musl`.
For Windows, use `build:native` rather than copying a default Cargo build:
it links the compiler runtime statically so the single EXE needs no extra DLLs.
After rebuilding, reload Pi and run `/computer status` on the target. Its new
SHA-256 selects a fresh cache entry; no manual DLL installation is needed.
macOS builds require a recent Apple SDK and `codesign`. The JS build packages
only existing native builds and does not invoke Cargo.

```sh
bun run --cwd extensions/computer-use build:native
pi -e ./extensions/computer-use/index.ts
```

## Screen coordinates

All numeric coordinates are absolute. X increases to the right, Y downwards.
Displays to the left or above the primary display can have negative origins.
Use `status` for monitor IDs, cursor position, capabilities and the virtual screen bounds.
Use `windows` for visible window IDs, titles and rectangles. IDs are strings.

| Screenshot | Tool arguments |
| --- | --- |
| Primary display | `{"action":"screenshot"}` |
| One monitor | `{"action":"screenshot","scope":"monitor","monitor":"0"}` |
| Virtual screen | `{"action":"screenshot","scope":"all"}` |
| Region | `{"action":"screenshot","scope":"region","x":200,"y":70,"width":600,"height":400}` |
| Window | `{"action":"screenshot","scope":"window","window":"123"}` |
| Part of a window | `{"action":"screenshot","window":"123","x":"window.x + 12","y":"window.y + 30","width":"window.width / 2","height":120}` |

Substitute the IDs reported by the current target. A window capture crops the
visible screen to its bounds, including any overlapping windows. On X11 these
are client bounds. Minimized windows may be absent. Window geometry is rechecked
before the action. The window ID supplies variables and a guard, with no
automatic offset. A guarded pointer press checks which window is actually
at the point. It does not raise a covered window or click through another
application. A drag can end outside its starting window.

On Windows, `windows` includes `pid` and identifies a directly owned window
by `owner` when its visible root owner is in the same process. A floating
command bar may have an empty `title` and **its own ID**. Use the bar's ID
for `window.*` coordinates relative to the bar. The main window guard also
accepts hits on its enabled untitled panels, not on arbitrary windows from
the same process. Target named popups and modal dialogs by their own IDs.

The result includes the actual capture rectangle in `area`. Add `area.x` and
`area.y` to original PNG pixel offsets. A resized preview must be mapped back to
the original dimensions first. On macOS one PNG pixel represents one global
Quartz point. Captures are capped at 25 megapixels and 32 MiB. Add
`"path":"artifacts/view.png"` to also save a new PNG in the active workspace.
The plugin checks for existing files before writing.

Expressions support decimal literals, parentheses, unary signs and
`+ - * /`. Use `screen`, `monitor` or `window` with `.x`, `.y`, `.width`,
`.height`, `.right`, `.bottom`, `.centerX` or `.centerY`. `.left` and `.top`
are aliases for `.x` and `.y`. Right and bottom are exclusive. `cursor.x` and `cursor.y` use the system position sampled when an
action is prepared. Animation starts at the actual position on the target
when the request arrives. Both `cursor` and `systemCursor` report the same
observed position.
Results round to whole screen units. Expressions never execute code.

## Capture after input and wait

Add `captureAfter` to an input action, `sequence` or standalone `wait` to return
one PNG together with the action result. `true` captures the specified window,
otherwise the selected monitor (primary by default). An object specifies a
separate screenshot using `scope`, `monitor`, `window` or a complete region.
A region referencing `window.*` or `monitor.*` inherits the corresponding
outer ID unless the crop supplies its own. Absolute regions stay independent.
Use the outer `path` to also save the PNG. Capture is opt-in.

```json
{"action":"click","x":420,"y":340,"window":"123","holdMs":40,"captureAfter":true,"settleMs":250}
{"action":"key","key":"Enter","focusId":"FOCUS_ID","captureAfter":{"x":80,"y":120,"width":500,"height":240}}
{"action":"wait","ms":400,"captureAfter":true}
```

`settleMs` pauses after input, before any capture (0–5000 ms; default 150 ms
with capture, otherwise 0). Standalone `wait` pauses for `ms` (0–5000) with no
additional default delay and is available in view-only mode. A `wait` inside
`sequence` runs on the target, including during a drag. A post-action capture
rechecks desktop geometry and the cursor, so `cursor.x` and `cursor.y` refer
to the new position. Split at decision points. If capture or saving fails after
input, observe again instead of repeating the input.

## Verify changes and wait for conditions

For a click, key, type, move, scroll, double-click or sequence, set
`verifyChange: true` and `captureAfter` to compare a screenshot taken just
before input with the settled result. Prefer a small, fixed rectangle around
the expected change, away from animated UI, clocks and carets. The baseline
is not shown or saved. Only the **whole sequence** is checked, not each step.

For the three-line example above, first inspect a blank canvas with the pencil
selected. Replace the example window ID and coordinates with the observed ones.
Each check covers a separate strip of the canvas.

```json
{
  "action": "sequence",
  "window": "123",
  "steps": [
    {"action": "drag", "x": 100, "y": 200, "toX": 400, "toY": 200},
    {"action": "drag", "x": 100, "y": 240, "toX": 400, "toY": 240},
    {"action": "drag", "x": 100, "y": 280, "toX": 400, "toY": 280}
  ],
  "captureAfter": {"x": 90, "y": 190, "width": 320, "height": 100},
  "verifyChange": true,
  "verifyRegions": [
    {"x": 90, "y": 190, "width": 320, "height": 20, "minChangedWidth": 290},
    {"x": 90, "y": 230, "width": 320, "height": 20, "minChangedWidth": 290},
    {"x": 90, "y": 270, "width": 320, "height": 20, "minChangedWidth": 290}
  ],
  "diffOnly": true
}
```

If the second drag leaves a dot, `regions[1].changed` and the overall `changed`
are both `false`. The cropped image still shows the marks that were made.

- `changedPixels` counts pixels where any decoded RGB channel differs by more
  than `tolerance` (0–254, default 0). `changed` means that count reached
  `minChangedPixels` (default 1). `changeBounds` encloses all differing pixels
  in absolute coordinates, or is `null` if none differed.
- `minChangedWidth` and `minChangedHeight` also require the changed bounding
  box to span at least that many pixels. They can reject an endpoint-only
  mark, but do not prove continuous coverage. These thresholds also work for
  visual waits.
- For a batch, `verifyRegions` accepts 1–16 absolute rectangles inside
  `captureAfter` (9 MP combined). Each has its own pixel/width/height minimums
  (default 1), using the same `tolerance` and before/after frames. `regions`
  returns per-rectangle results in order, indexed from zero. `changed` requires
  the whole capture and **all** rectangles to meet their thresholds. Changes
  are measured at the end, not between steps. Nothing is retried.
- `diffOnly: true` returns the after-image cropped to those bounds. Use `area`
  for mapping this PNG and `comparedArea` for the original crop. With no
  differing pixels there is no PNG (`imageOmitted: true`). Omit `path` in
  this mode. Otherwise, the full requested after-image is returned.
- A change does not prove the desired effect. No change does not prove that
  input failed. **No input is retried.** If the baseline is invalid no input
  is sent; if comparison fails after dispatch, observe before deciding what
  to do. Moving or resizing the comparison area invalidates the comparison.
- Comparisons are limited to 9 megapixels per non-interlaced PNG. Decoding
  happens on the Pi host; on remote desktops each sample crosses the pipe.

`waitUntil` is read-only. It observes immediately and returns `matched`,
`timedOut`, `samples` and `waitedMs`. Check `matched` before acting. Timeout
is a normal result, not permission to repeat an action. Esc and cancellation
interrupt the wait. `timeoutMs` is 50–30000 (default 5000), `intervalMs` is
50–5000 (default 250) between polls. Windows window and focus conditions
instead subscribe to WinEvents, sample immediately and resample on signals.
Here `intervalMs` controls a fallback check (default 1000 ms) for providers
that omit notifications. The wait runs on the target in one request; visual
conditions and other platforms still poll.

```json
{"action":"waitUntil","condition":"window","title":"Editor","timeoutMs":8000}
{"action":"waitUntil","condition":"windowGone","window":"123"}
{"action":"waitUntil","condition":"focusChanged","focusId":"PREVIOUS_FOCUS_ID"}
{"action":"waitUntil","condition":"changed","captureAfter":{"x":100,"y":80,"width":400,"height":200},"minChangedPixels":10}
{"action":"waitUntil","condition":"stable","captureAfter":{"window":"123"},"stableMs":500}
```

Window conditions match a visible ID or case-insensitive title substring
(both if supplied); focus compares against a previous `focusId`. These
conditions take no screenshots. `changed` compares to the first observation
of **this wait**; use `verifyChange` instead for a change that could have
already happened. `stable` requires at least two observations and a quiet
period of `stableMs` (50–30000, default 500) since the last significant
change. Both visual waits require `captureAfter`, accept the same pixel
thresholds and return only the last sampled PNG, if any.

### Windows: subscribe before input

Attach `waitFor` to a pointer or keyboard action or a whole `sequence`. The
helper subscribes and snapshots the baseline **before dispatch**, checks the
resulting state after input and waits up to `waitFor.timeoutMs` (50–30000,
default 5000). `settleMs` and `captureAfter` follow the wait, even on timeout.
The outer `window` guards input; `waitFor.window` filters the resulting state.
Use a fixed crop or monitor rather than capturing a window you expect to close.

```json
{"action":"click","window":"123","x":450,"y":360,"waitFor":{"event":"windowOpened","title":"Save As","timeoutMs":3000},"captureAfter":{"x":350,"y":200,"width":600,"height":400}}
{"action":"key","key":"Tab","focusId":"PREVIOUS_FOCUS_ID","waitFor":{"event":"focusChanged"}}
```

- `windowOpened` matches a newly matching visible window ID, not a matching
  window that was already present. `windowClosed` requires an initial match
  and waits until no visible matches remain. Both require `title` or `window`.
  As with `windows`, hiding, minimizing and renaming can affect visibility or
  title matches. Use an ID for a particular window.
- `foregroundChanged` requires a different foreground window, optionally
  filtered by `title` or `window`. `focusChanged` compares the current keyboard
  target with the pre-input focus ID; do not supply a nested window or title.
- Inspect `waitFor.matched` and `waitFor.timedOut` separately from `sent` or
  `completed`. `source: "winEvent"`, `samples`, `signals` (coalesced wakeups)
  and `waitedMs` describe the observation, not the input. An immediate match
  can have zero wakeups. Notifications prompt a state check, not an event log:
  a transient change reversed before sampling does not count, and another
  application or the user can cause a change. No background subscription is
  retained. Unsupported platforms reject `waitFor` before dispatch.

## Pointer actions and sequences

Use `click` or `doubleclick` directly at the target. Both approach the point
once. The existing `click` with `count: 2` also performs a double-click.

```json
{"action":"move","x":180,"y":220,"mode":"instant"}
{"action":"click","x":400,"y":360,"button":"right"}
{"action":"doubleclick","window":"123","x":"window.centerX","y":"window.bottom - 20"}
{"action":"scroll","x":400,"y":360,"delta":3}
```

`trajectory` selects the path independently of speed. Use `"curve"` for
ordinary smooth travel and `"straight"` (default) for precision. The native
helper bends the path from the live pointer, reversing or reducing the bend
near edges. Short moves (under 30 px), cross-monitor moves and paths without
room for the curve stay straight. A visible bend needs intermediate samples.
Do not combine an explicit trajectory with `mode:"instant"`.

```json
{"action":"move","x":720,"y":360,"trajectory":"curve"}
```

A sequence trajectory applies to free travel, not to movement while a button
is held. To bend a stroke, set `trajectory:"curve"` on that `drag` or on the
specific held `move`. Each destination remains an exact vertex; there is no
automatic corner rounding. An instant step ignores inherited motion options.

`durationMs` (1–5000) controls movement time, not how long a button stays
down. `moveSteps` (1–240) sets the number of samples including the final
point, and `easing` selects `linear` or `easeInOut` (default). With only a
duration, Pi plans about 60 samples/second, capped at 240. Actual
timing depends on the OS. Use `mode: "instant"` instead of timing parameters
to jump. These options can be defaults on a sequence, or set per positioned
step. An instant step skips inherited timings; explicit step timings override
an instant default. `holdMs` (0–5000) sets the press time of each click or
double-click. A long hold may prevent an app from detecting a double-click.

```json
{
  "action": "sequence", "mode": "instant", "settleMs": 100,
  "captureAfter": {"x": 80, "y": 80, "width": 400, "height": 300},
  "steps": [
    {"action":"mousedown", "x":100, "y":100},
    {"action":"wait", "ms":60},
    {"action":"move", "x":380, "y":260, "durationMs":300, "moveSteps":18, "easing":"linear"},
    {"action":"wait", "ms":40},
    {"action":"mouseup"}
  ]
}
```

All positioned steps accept arithmetic in `x` and `y`, including both
`toX` and `toY` on a drag. For example, move to a window-relative point,
then drag from there towards the right edge of the selected monitor:

```json
{
  "action": "sequence", "window": "123",
  "steps": [
    {"action":"move", "x":"window.left + 40", "y":"window.centerY"},
    {"action":"drag", "x":"cursor.x", "y":"cursor.y", "toX":"monitor.right - 40", "toY":"screen.centerY"}
  ],
  "captureAfter": {"x":"window.x + 20", "y":"window.centerY - 40", "width":160, "height":80}
}
```

Use a `drag` **step inside `sequence`** for each independent stroke. It jumps to
`x,y`, presses once, moves to `toX,toY` and releases. Motion options apply to
the stroke, which is smooth even in an instant sequence unless the step itself
specifies `mode: "instant"`. Endpoint expressions use the start as `cursor`.
Each stroke counts as one step, including in failure diagnostics. All endpoints
and the time budget are checked before dispatch.

```json
{"action":"sequence","durationMs":180,"steps":[
  {"action":"drag","x":120,"y":200,"toX":350,"toY":200},
  {"action":"drag","x":145,"y":220,"toX":325,"toY":220}
],"captureAfter":{"x":100,"y":170,"width":280,"height":80}}
```

For a continuous polyline, use one `mousedown`, one `move` per subsequent
vertex and one `mouseup`. Separate `drag` steps would release between vertices.
The example jumps to the start, presses once, holds for 350 ms,
moves through two points and releases once.

```json
{
  "action": "sequence",
  "steps": [
    {"action": "mousedown", "x": 180, "y": 220, "mode": "instant"},
    {"action": "wait", "ms": 350},
    {"action": "move", "x": 400, "y": 220, "mode": "smooth"},
    {"action": "move", "x": 400, "y": 360, "mode": "smooth"},
    {"action": "mouseup"}
  ]
}
```

- `modifiers` is a list of distinct `shift`, `ctrl` and `alt` names on `click`,
  `doubleclick`, `scroll`, `drag` or `mousedown`. They apply from the press
  through release, not across calls. Put them on `mousedown`, not subsequent
  moves or `mouseup`. Windows requires the control indicator for emergency
  release. X11 uses XTEST; macOS sets event flags. The OS or window manager
  can intercept combinations. Release physical modifiers before use.

```json
{
  "action":"sequence", "window":"123",
  "steps":[{"action":"drag","modifiers":["shift"],"x":120,"y":120,"toX":320,"toY":320}],
  "captureAfter":{"x":100,"y":100,"width":240,"height":240},
  "verifyChange":true, "minChangedWidth":180, "minChangedHeight":180,
  "verifyRegions":[{"x":110,"y":110,"width":20,"height":20},{"x":310,"y":310,"width":20,"height":20}]
}
```

- Pair `mousedown` and `mouseup` inside one sequence. Choose `left` (default),
  `middle` or `right` on press. Release inherits the button. Only `move`,
  `wait` and `mouseup` are valid while held. Omit the moves for a long press.
- Inside a sequence, `mousedown`, `click`, `doubleclick` and `scroll` can omit
  both coordinates to use the current system pointer. `move` always needs both.
  Positive scroll steps move down, negative steps move up.
- On Windows, `move` and the approach to a drag use non-coalesced `SendInput`
  motion, just like the stroke. This preserves the first stroke after switching
  tools in Paint, including `move` followed by `mousedown` at the current point.
  No additional click or retry is sent.
- A sequence-level `window` sets the default. Pointer and keyboard steps
  can override it. Without a default, a single distinct ID still guards all
  steps; for multiple IDs name the window on **each** input step. A held
  drag inherits the press window through release and cannot switch mid-drag.
  `wait` has no target. A step can override `monitor` for its coordinates,
  including both ends of a drag. Coordinates use
  the same screen grid throughout. `cursor.x` and `cursor.y` start at the
  observed position and advance to each planned point. Actual movement
  starts at the live pointer, which the user can still move.
- The plugin checks all steps before input, then sends one input request
  after the desktop check. A sequence takes 1–128 steps with up to 5 seconds per
  wait and an estimated 18 seconds of input to fit the helper timeout.
- A failed step stops the sequence. Earlier changes remain in place. Inspect
  the desktop before retrying. Press Esc to cancel with the indicator enabled.
  A successful result includes the completed step count and final cursor. A completed action means events were sent, not
  that the application accepted them. After switching tools, inspect the first
  result before drawing a batch. Do not inject an extra click to force focus.

You can combine pointer actions, shortcuts and literal text. Supply the
expected window when known. Each keyboard step checks focus on the target
and accepts its own optional `focusId`. Split the sequence to inspect the
new focus after a change if the destination is uncertain.

```json
{
  "action": "sequence",
  "window": "123",
  "steps": [
    {"action": "click", "x": "window.x + 80", "y": "window.y + 150"},
    {"action": "key", "key": "Ctrl+A"},
    {"action": "type", "text": "Hello"},
    {"action": "key", "key": "Tab"}
  ]
}
```

For example, with a known drawing window and an already open command bar,
use each one's coordinates or keyboard target in a single request:

```json
{
  "action":"sequence", "window":"123",
  "steps":[
    {"action":"move","x":"window.centerX","y":"window.centerY"},
    {"action":"type","window":"456","text":"LINE"}
  ],
  "captureAfter":{"window":"456"}
}
```

This does not send Enter. Verify the destination before submitting a command.
Use `captureAfter.window` for a specific panel; `captureAfter:true` uses the
default window, or the selected/primary monitor if there is no default.
All target IDs must already be visible when the batch starts. Split the
batch to discover a new popup or reobserve a moved or retitled window.

If an action opens an editor, stop at that boundary. Observe its window,
focus and selection before sending text. The helper does not transfer the
remaining characters of a `type` to another control, even if it belongs to
the same process. After an interruption, check what arrived; do not replay
the batch. Submit separately only after verifying the result.

## Window management

Choose an ID from `windows`. Visible windows and `minimized` windows are separate. Restore a minimized window before other operations. The helper rechecks the window title and bounds right before sending a request. `sent` is not confirmation: a window manager can deny activation, constrain geometry or show a save dialog. Observe `windows` again. `close` never kills the process.

```json
{"action":"window","window":"123","operation":"activate"}
{"action":"window","window":"123","operation":"move","x":"monitor.x + 30","y":"monitor.y + 60"}
{"action":"window","window":"123","operation":"resize","width":"monitor.width / 2","height":600}
```

On Windows, `activate` checks the exact foreground window. `foreground:true` with `sent:false` means it was already in front. Otherwise the helper requests activation once and observes for up to 600 ms, including when Windows initially reports failure. An unconfirmed request is an error. Check `focus` and `windows`; if Windows blocks activation, bring the target forward manually. The helper never sends Alt, attaches input queues or clicks a page to force activation. A foreground window does not prove that a particular browser tab or field has focus. `focus` distinguishes missing keyboard focus, inconsistent foreground handles, a minimized window, and an untitled surface with no verified owner. These are observation failures, not permission to force activation.

Other operations: `minimize`, `maximize`, `restore`, `close`. Move requires an on-screen origin; resize takes positive dimensions. X11 requires a cooperating EWMH window manager. macOS uses Accessibility and maps maximize/restore to zoom where the window exposes its current state; some apps hide minimized windows, omit zoom state, or do not allow resizing. Windows respects foreground activation restrictions. Window-management `captureAfter:true` captures a monitor, since the old window may no longer exist.

## Clipboard

The clipboard belongs to the **target** desktop. Use these actions only when requested. Do not read, replace or clear a personal clipboard for testing or cleanup. Test with synthetic data on an isolated desktop with an empty clipboard and sharing, history and synchronization disabled. Read and write are independent capabilities and both are blocked in view-only mode. A read returns plain text to the model and history; a write **replaces** the old contents, including non-text formats. The limit is 16,384 UTF-16 units. X11 requires a persistent worker for write: the selection lasts until ownership changes or the worker exits, not across sessions. One-shot X11 transports can read but cannot keep ownership after exit.

```json
{"action":"clipboard","operation":"status"}
{"action":"clipboard","operation":"read"}
{"action":"clipboard","operation":"write","text":"Example text"}
{"action":"clipboard","operation":"copy","focusId":"SOURCE_ID"}
{"action":"clipboard","operation":"paste","window":"456","focusId":"DESTINATION_ID"}
{"action":"clipboard","operation":"clear"}
```

| Operation | Required features | Effect |
| --- | --- | --- |
| `status` | `clipboardRead` | `empty`, `hasText`, `hasImage`, `hasFiles` only. Common advertised formats, not a content check or support for reading files/images. |
| `read` | `clipboardRead` | Return plain text. |
| `write`, `clear` | `clipboardWrite` | Replace or clear all formats on the active clipboard. This does not clear clipboard history. |
| `copy` | `keyboard`, `clipboardWrite` | Send Ctrl+C (Cmd+C on Mac) once to copy the selection. |
| `paste` | `keyboard`, `clipboardRead`, `paste` | Send Ctrl+V (Cmd+V on Mac) once with the existing clipboard, without supplying `text`. |

`copy` and `paste` require an observed `window` or `focusId` and a confirmed non-password target. X11 requires a focused AT-SPI editable field and XFixes. Neither action returns clipboard contents. The receiving application chooses the format; pasting can disclose sensitive data to it. A requested screenshot can show pasted content. `clipboardChanged` means a change was observed within 500 ms of copying, not proof of what was copied. If false, do not paste: the old contents may still be there.

**Temporary paste of supplied text** is a different operation:

```json
{"action":"type","method":"paste","focusId":"FOCUS_ID","text":"Example text"}
{"action":"sequence","window":"123","steps":[{"action":"type","method":"paste","text":"Example text"},{"action":"wait","ms":100}]}
```

In a sequence `paste` is the only explicit `method`. Omit `typeDelayMs`; each paste accepts up to 1,024 UTF-16 units and reserves 2.1 seconds of the 18-second budget. It runs on the target in step order, with the same focus and restoration checks as standalone paste. A failure stops subsequent steps.

Temporary paste requires `paste` and `keyboard`, not a clipboard read grant. It does not return previous contents. It uses Ctrl+V or Cmd+V, not direct insertion.

- X11 requires an empty selection and waits for a data request. macOS accepts an empty clipboard or a single plain-text item.
- Windows backs up the empty clipboard or supported text formats locally before writing (up to 16 formats, 4 MiB total). This includes Unicode/ANSI/OEM text, locale, common RTF and HTML formats and selected clipboard metadata. Unknown, private, image or file formats are refused before replacement. Copies containing OLE objects may be refused even if they also contain plain text.
- Windows keeps the temporary owner alive, checks the version after closing the clipboard and attempts restoration even on failure before Ctrl+V. After dispatch it normally waits 300 ms. It will not overwrite a changed owner or version. If restoration fails, check the clipboard as well as the target app. `Ctrl+V not sent` differs from `Ctrl+V may have been sent`.

Clipboard managers and other apps can observe the temporary text. A slow app, competing change, busy clipboard or abrupt worker exit can prevent paste or restoration. Do not use secrets. Never automatically repeat a paste.

## Keyboard and focus

You do not need to call `focus` before every keystroke. Use the observed
`window` for normal keyboard input, or pin one exact field using the latest
`focusId`. When the input result is uncertain, `focus` returns the current
`window` with its ID and screen bounds, a `focusId`, and available control
metadata in `element`. It leaves the active window unchanged. Never carry a
field ID across a focus change.

```json
{"action":"key","window":"123","key":"Ctrl+A"}
{"action":"type","window":"123","text":"Hello world","focusId":"CURRENT_FIELD_ID"}
{"action":"key","window":"123","key":"Tab"}
```

- Standalone `type` accepts up to **16,384 UTF-16 units** after CRLF normalization. `method` is `auto` by default. For long text it prefers a single native edit when `focus` reports `nativeInsert`; otherwise it plans Unicode-safe parts with the same focus guard. `keyboard` forces keystrokes; `native` requires a supported direct edit; `paste` is explicit only. Auto never uses the clipboard. None switches input methods. Positive `typeDelayMs` requires auto or keyboard.
- `verifyText:true` requires direct insertion and returns `verified:true` after an exact local comparison, never the document. Windows checks a bounded non-password document (under 65,536 units including headroom). Linux compares the inserted AT-SPI text range and requires a collapsed selection for native insertion. macOS can set `AXSelectedText` when supported but rejects exact verification before writing. Paste and keyboard paths cannot verify text. A failed verification may follow a successful edit; observe, do not resend.
- Use multiline text only in a verified multiline
  editor: on the keyboard path LF and CRLF send **Enter**, which can submit a
  form, message or command. Use `key` for an actual Enter or Tab keystroke.
- For long text on Windows, prefer a standalone `type` with `focusId` and
  no delay. In supported Unicode multiline Edit/RichEdit controls,
  the helper inserts the whole string at the caret
  or replaces the current selection in one undoable `EM_REPLACESEL` operation.
  Line breaks are literal, not keypresses. `typeMethod: "replaceSelection"`
  means the final caret position matched the expected UTF-16 advance. This
  catches truncation, not same-length substitutions. By default the helper does not
  read back the document. An uncertain edit is never resent as keystrokes.
- Other supported Windows fields, positive `typeDelayMs`, and
  typing after queued mouse or keyboard input in the same sequence use
  `SendInput`. This prevents an edit overtaking e.g. Ctrl+A. A standalone
  result reports `typeMethod: "sendInput"` on this path. Non-ASCII requests
  send one Unicode code point at a time with an 8 ms minimum gap; pure ASCII
  retains the fast path. `typeDelayMs` (0–1000) requests spacing in ms between
  code points. `sent` alone confirms dispatch, not what the app accepted.
  Verify before sending more text.
  A sequence is still limited to 1,024 UTF-16 units per type step and 18 s estimated total. Standalone keyboard parts use the same limits per part, with 180 s estimated total. Multipart input cannot use `waitFor` or `verifyChange`. A failure stops remaining parts; earlier edits are not rolled back.
  Example: `{"action":"type","text":"first line\nsecond line","typeDelayMs":25,"focusId":"FOCUS_ID"}`.
  The result omits
  the typed text, but tool arguments can persist in Pi history. Avoid secrets.
- `key` sends one key or chord. Combine Ctrl, Shift, Alt and Meta with a letter,
  digit, F1–F12, an arrow, Enter, Escape, Tab, Space, Backspace, Delete,
  Home, End, PageUp or PageDown. Cmd and Win map to Meta. For example,
  `Cmd+A` selects all on macOS and `Shift+Tab` moves focus backwards.
- `key` and `type` can target an observed `window` without a separate `focus`
  call. If necessary and `windowManagement` is enabled, the bridge requests
  activation once and waits for the OS to confirm the target. It never forces
  activation or clicks to focus. A disabled feature, denied request or wrong
  receiver stops input. Without a window, input uses the current focus.
  `focusId` pins a specific field even when a window is specified. Activation
  can change the desktop before a stale field or unsupported edit is refused.
- `click`, `doubleclick`, `sequence`, `key`, window activation and native or
  browser element actions sample the desktop receiver **after** dispatch on the
  target. Two matching samples return `focusWindow` (window ID), `focusId` and
  optionally `focusRole`. No extra SSH request or field text is needed. The
  `key` result's `window` and `inputFocusId` describe the original recipient;
  they can differ from the post-action focus and the earlier `waitFor` event.
  `focusStatus:"unavailable"` means no stable hint; use `focus` if needed,
  never replay the action. A hint is a snapshot, not proof of application state.
- To follow changes **within** the same window, use `window` and omit the
  optional `focusId` on the next step. Windows waits for two consistent
  receiver observations before guarded keyboard input. For example:

  ```json
  {"action":"sequence","window":"123","steps":[{"action":"click","x":300,"y":220},{"action":"key","key":"Ctrl+L"}]}
  ```

  Check whether the address bar was focused. If the returned `focusWindow`
  instead identifies a new dialog, inspect that window and start a new batch
  with its ID. A subsequent keyboard step targeting the same window does not
  automatically reactivate it over a dialog. A deliberate switch to another
  observed window can request activation. `focusId` is not a `dom:` or native
  `element` reference; use `browser` or `control` for their listed operations.
- Windows sequences tolerate the addition or removal of a leading `* ` or `● `
  edit marker on the same foreground frame after a prior step. The window ID,
  process, owner, geometry and remaining title must still match. A marker
  change during keyboard focus checks restarts the pair of stable samples;
  it does not authorize another window or replay an input. A failed step can
  have partial effects; inspect the result instead of replaying the batch.
- A tabbed Windows document can also change its title after a `type` or
  Ctrl+V. A guarded keyboard continuation can accept one changed title
  starting with `*` and retaining the original ` - …` suffix. It requires the
  same foreground frame, process, geometry, native multiline document, UIA
  editor identity and uniquely selected tab identity. Missing evidence keeps
  strict title checks. The helper checks tab identity at the edit and on an
  actual title change, not on every keystroke. Waits preserve the pin; a focus
  change, pointer input, activation or window switch ends it. No clipboard or
  editor text is read to predict a title.
- Enter uses the same focus checks as other keys. If the next step depends on
  a transition, observe it or use `waitFor` rather than assuming a fixed delay.
- On Windows, `focus.textInput` indicates whether literal input, including
  `method:"paste"`, is available. A control that explicitly reports itself
  writable need not expose a text-reading pattern or a particular role. If
  that flag is unavailable, a supported native editor or UIA Edit qualifies.
  Disabled, password and explicitly read-only controls do not. Focus the actual
  editor and verify the selection.
  For individual key steps, check `imeMode` from `action:"focus"`.
  This read-only Windows IME hint is `native` (native script or full-width),
  `alphanumeric`, `closed`, or `unknown`. Legacy IME reports can be incomplete;
  the tool never reads composition text or changes the input method. Space
  may commit a conversion rather than insert a space. Prefer menus if unsure.
  Verify short ASCII `key` sequences visually before submitting.
  Shifted letter shortcuts use scan codes
  when the active keyboard layout maps the whole chord unambiguously. No
  alternate input method is tried after dispatch.
- Standalone keyboard input prepares the target **before** the verification
  baseline and event subscription. Windows verifies the prepared field again at
  dispatch without another settling delay. All parts use the same focus ID; a change
  stops later parts without reactivation. Earlier input may already have
  reached the app. In a sequence, activation is part of the observed batch
  and can itself satisfy a focus or foreground event.
- If the foreground receiver is an enabled, untitled Windows panel directly
  owned by the requested frame, the frame also accepts a confirmed focused,
  non-password UIA Edit from that same process. The returned `window` for
  standalone input is the actual receiver ID. Use an exact panel ID when
  you need a specific field. Verify the result before continuing.
- Windows uses native focus handles and available UI Automation data. macOS
  uses Accessibility. Password or unverified fields reject `type`. X11 binds the focused window, X child and, for verified editable fields, the AT-SPI object. X11 temporarily assigns
  Unicode characters to unused keycodes and clears them after each batch.

## Cross-platform controls

`inspect` lists a visible window's controls. `find` searches on the target with case-sensitive equality on `control` fields: `role`, `name`, `automationId`, `enabled`, `selected` or `toggle`. It returns up to 20 matches. `scanIncomplete` means the search could not establish absence or uniqueness; `resultsLimited` means some matches were omitted. Either sets `truncated`. A focused Windows match can be reported without actions even when the scan is incomplete. Roles are provider-specific; use the observed value, for example `ControlType.Button`, `AXButton` or `Button`.

```json
{"action":"inspect","window":"123"}
{"action":"find","window":"123","control":{"name":"Preview","enabled":true}}
{"action":"control","window":"123","element":"atspi:0123456789abcdef01234567","operation":"toggle"}
```

Use the current `element` (`uia:`, `ax:` or `atspi:`) and **only** listed `operations`: `invoke`, `toggle`, `select`, `expand` or `collapse`. Availability depends on the provider. Native actions address the provider directly, even when another window is in front. The window must still be visible (not minimized), with a complete tree and a fresh, enabled control inside it. The app may change focus as a result. There is no coordinate fallback. Reinspect after changes. Inspection and event waits visit at most 200 nodes to depth 15. Targeted find and reference revalidation visit at most 1,024 nodes to depth 24. All omit protected subtrees and do not request editable values. `controls` on the desktop identifies the provider, not a guarantee every app is accessible. Control event waits are Windows-only.

## Windows UI Automation

`{"action":"inspect","window":"123"}` reads the control tree (200 nodes,
depth 15). Entries include role, name, focus, enabled state and, when available,
`automationId`, bounds, `toggle` or `selected`. Password subtrees are omitted.
Custom-drawn controls may not expose UIA. Labels are untrusted data.
The bridge reports `truncated: true` and withholds action references
when a traversal hits its limit or cannot determine password protection.
It will not use an incomplete tree to confirm a wait or operate a control.

Windows `find` and control waits accept the exact UIA short role `Button`
or its full form `ControlType.Button`; results use the full form. An unknown
role is an error, not a successful `controlGone` check. Other providers keep
their own role names.

For unqualified and collection-item searches, `virtualizationPossible:true`
means the provider may expose only part of a list, tree or grid. An empty
result then has `scanIncomplete:true`, not `resultsLimited:true` merely
because items may be offscreen. `controlGone` cannot confirm disappearance
from such a miss. Visible references are still checked individually. A
search never scrolls, changes selection or materializes items. If appropriate,
bring the relevant area into view as a separate action and search again.

For a visible, enabled control use its current `element` and one of its
`operations`: `invoke` activates the control, `toggle` advances its state,
`select` uses SelectionItemPattern.Select (which can replace the selection), and `expand` or `collapse` uses ExpandCollapsePattern. `uia` remains a Windows alias for `control`.
Supply the inspected window ID, not necessarily the foreground window. The
helper rechecks the control's runtime identity, name, role, supported operations,
toggle/selection state, bounds and enabled window. If anything has changed, inspect again. Do not invent references or
automatically retry. No input value is read or written and the plugin does not
move the mouse or fall back to a click. View-only mode blocks `uia`.

```json
{"action":"uia","window":"123","element":"uia:0123456789abcdef01234567","operation":"toggle","waitFor":{"event":"controlState","control":{"name":"Preview","role":"ControlType.CheckBox","toggle":"On"}}}
{"action":"waitUntil","window":"123","condition":"controlAppeared","control":{"name":"Ready"}}
{"action":"waitUntil","window":"123","condition":"controlGone","control":{"automationId":"progress"}}
```

Control waits use exact case-sensitive `name` or `automationId` (or both)
and optional `role`. They require a unique visible match for `controlAppeared`,
none for `controlGone`, or a unique match with all specified `enabled`,
`selected` and/or `toggle` properties for `controlState`. Toggle values are
`On`, `Off` or `Indeterminate`. Ambiguity, incomplete trees and loss of the
window are errors, not proof that a control disappeared.

Use read-only `waitUntil` for a state that may already hold. Input `waitFor`
subscribes before dispatch and rejects an already satisfied control condition
**without sending input**. It uses `waitFor.window` or the input window.
UIA structure and property notifications wake a fresh check of the window's
subtree; a periodic reconciliation covers missing provider notifications.
Check `matched`, `source: "uia"` and `control` (null if absent) on the wait
result. Only the final observed state counts. UIA operations also support
window/focus waits, `captureAfter` and `verifyChange`.

## Read-only browser inspection

Choose desktop input, native controls or browser operations according to the
observed UI. Browsers do not require a special workflow or a debugging port
for ordinary desktop input.

- For optional Chrome DevTools Protocol (CDP) operations, use a dedicated
  profile already listening locally. For example, start a test instance on Linux with
  `chromium --remote-debugging-address=127.0.0.1 --remote-debugging-port=9222 --user-data-dir="$(mktemp -d)"`.
  Keep the debugging port private. The plugin does not change your browser,
  enable debugging, or attach to an ordinary non-debug session.
- Use `tabs` for the page ID, then `find` with at least one of `control.name`,
  `automationId` (HTML `id`) or `role`. Combine fields for an exact match.
  Browser `role` accepts any HTML tag or explicit ARIA role, not just known
  controls. For example, `article` finds both `<article>` and `<div role="article">`.
  `textbox` also matches `searchbox`. `text` finds short text snippets.
  `aria-label` takes precedence over nested button or link text.
- `find` includes up to 512 characters of container `text`. `textTruncated`
  marks a clipped preview or label. Use a returned `element` with `read` in
  its `operations` to read that container's text and links, or pass the same
  `element` to `find` to search only its descendants. A stale or wrong-tab
  reference fails rather than widening the search. Reading does not grant input.

```jsonl
{"action":"browser","operation":"tabs"}
{"action":"browser","operation":"find","tab":"PAGE_ID","control":{"role":"article"},"limit":100}
{"action":"browser","operation":"read","tab":"PAGE_ID","element":"dom:0123456789abcdef01234567"}
{"action":"browser","operation":"find","tab":"PAGE_ID","element":"dom:0123456789abcdef01234567","control":{"role":"link"}}
```

- `find` and `read` return **50 rows by default**, up to 200 with `limit`.
  The 32 KiB row budget may fill first. To continue, repeat the same query
  with `offset` set to the returned `nextOffset`, not the requested limit.
  `find` also accepts pagination inside `control`. `read` counts text fragments
  and links together; `continued:true` joins the first fragment to the previous
  page without a space. Pages reflect the live document, not a frozen snapshot.
  `resultsLimited` means another match was omitted; `scanIncomplete` means
  some nodes were not searched. Either sets `truncated`. There is no DOM dump.
- `find` and `read` resolve `href` against the document's base URL without
  opening it. Returned URLs retain usernames, passwords, query parameters
  and fragments. **Secrets in links can reach the model and session history.**
  `hrefRedacted` indicates the entire address was omitted (no host, inline
  data, script, file or blob URL, or more than 4096 bytes).
- All CDP `page` targets, including internal and extension pages, use the same
  queries. The browser may decline a request. Script bodies, field values,
  editable contents and user-agent shadow trees are omitted. An editable
  element's declared role and label can still match. Use a screenshot for
  viewport positioning. `focused:true` marks the top document's `:focus`,
  which can be a shadow host. Confirm focus before typing.
- Set `PI_COMPUTER_CDP_PORT` in Pi's environment to change the default port
  9222. The native worker connects directly to `127.0.0.1` on the **target**
  without using proxies, following redirects or trusting advertised debugger
  URLs. It returns at most 100 page IDs and titles. `find` and `read` check the
  ID against a fresh list, then send only `DOM.getDocument` and a fixed
  `DOM.querySelector` for `:focus`, never page scripts. Password labels are
  omitted. Each request has an eight-second deadline. The native limits are
  2 MiB for the page list, 16 MiB per WebSocket message and 32,768 visited
  nodes over 64 levels.
- `browser` operations `tabs`, `find` and `read` require only `browserRead` and
  work in view-only mode or on a headless target without a display. Browser
  queries are separate from the native accessibility tree.
  Desktop actions still require an interactive desktop.

## Foreground browser input

`/computer start +browserInput` enables **only** `click`, `focus` and `type` on supported main-document elements. This also requires `browserRead`, plus `pointer` for click or `keyboard` for type. Select the actual foreground window from `windows` and page ID from `tabs`. `find` remains read-only. Use the DOM `id` as `automationId` or match `name` (aria-label, placeholder, alt or nested button/link text). Only returned `dom:` references are accepted. Use `action:"browser"` for those, **not** `control` or `uia`. `window` identifies the foreground desktop window, `tab` identifies a page in that window and `element` identifies a node on the page. These IDs are not interchangeable.

```json
{"action":"browser","operation":"find","tab":"PAGE_ID","control":{"automationId":"entry"}}
{"action":"browser","tab":"PAGE_ID","window":"123","element":"dom:0123456789abcdef01234567","operation":"focus"}
{"action":"browser","tab":"PAGE_ID","window":"123","element":"dom:0123456789abcdef01234567","operation":"type","text":"Hello","verifyText":true}
```

An enabled, standalone `div` or `span` with `role="button"` can be clicked
regardless of its keyboard tab order. Open shadow trees in the main document
support the same actions. The helper checks the target and each shadow host
for visibility and occlusion. It checks focus inside the field's actual root
when typing. Frames, closed roots and browser-managed shadow trees are not
input targets.

Input checks the desktop session, foreground window, page title, frame geometry,
document and node identity instead of testing browser brands or page schemes.
The target must be visible, enabled and unprotected. The helper uses a fixed
function in an isolated world for live checks, DOM activation, range replacement
and optional verification. Text is a data argument, never source code. The tool
exposes no user script, arbitrary CDP command, caller-supplied URL, selector or automatic tab
activation. A DOM click can submit a form or navigate, but a site may also
ignore it. Verify the outcome before proceeding.

## Helper lifecycle

The TypeScript host handles permissions, session policy, coordinates, timing,
receiver constraints, query aliases, label rules and result interpretation.
It sends a complete, bounded plan in one request. The Rust bridge exposes
platform capabilities and executes generic operations. It checks live window,
field and tab identities, input safety, leases and provider limits locally.
The bridge omits protected form values before sending results to the host.
This avoids per-step SSH round trips and keeps safety checks next to dispatch.

Use capabilities, not application names, executable paths, private widget IDs
or product-specific shortcuts. Neither layer redirects text between fields or
implements application workflows. The model chooses among enabled operations;
the helper rechecks the actual target before dispatch.

During a control or view session, desktop observations, input, PNGs and Windows
UIA operations share one worker. A versioned greeting precedes any request.
Requests are serialized; replies have a byte length, including raw
binary PNGs. Each request still checks current desktop state. A successful
sequence reports completed steps, not whether an app acted on each event.
The indicator and its watchdog remain independent. Passive probes outside a
session use one-shot helpers. Chromium CDP reuses the worker but opens a fresh
loopback connection per query.

Stop, agent end, cancellation and workspace changes close the pipe. A failed
worker never retries dispatched input. A subsequent call can start a fresh
worker. Windows and Linux workers can report window or focus guard failures
without restarting. The failed request still stops immediately. On Windows,
fixed numeric `captureAfter` regions without window or monitor references and
with at most 1000 ms of settling can share the input request. The helper
checks the display layout before the crop. Dynamic captures still re-query
the desktop separately. Remote executors without duplex support (including the file-backed
Windows `ssh.exe` client) and launchers that cannot complete the initial
handshake use one-shot execution. This restriction concerns the **client**,
not the Windows desktop: e.g. a Linux SSH client can reuse a Windows worker.

## SSH Remote

Use the matching SSH Remote source in this repository. It implements
`@99percentpeople/pi-ssh-remote/exec-v1`. Older file-only integrations are
rejected to prevent accidental local input. Connect with `/ssh devbox:~/project`
or a configured channel such as `/ssh paxri/devbox:~/project`. Startup, restore
and successful connections trigger a non-blocking desktop check if the verified
bridge is already cached remotely. The check is silent on headless hosts.
It checks keyboard, focus, mouse and capture capabilities without reading the
focused control, sending input or accessing screen pixels. It does not certify
the target application's permissions.

### Windows: same session only

Run Pi locally on the desktop or use a remote shell that already launches
processes inside that same unlocked interactive Windows session. `/computer status`
shows the Windows Session number; the `status` tool result includes `windowsSessionId`.
This is separate from the tool's `idle`, `active` or `stopped` lifecycle.
A normal Windows OpenSSH service shell often runs in Session 0. You can still
use its commands and files, but it cannot control the signed-in desktop. No
session transfer, scheduled task, privilege change or session switching is performed.

The worker and indicator check the session ID, active/unlocked WTS state and
whether the thread's Default desktop is receiving input. These checks also
apply to one-shot workers. During control, detection of a lock, disconnection,
secure desktop or session change stops the run instead of sending the remaining
steps. With the indicator disabled there is no idle monitor: checks run on
desktop requests and within native actions. Return to the intended desktop,
then explicitly run `/computer start` (or `/computer view`) and observe again.
Already sent input is not undone or automatically repeated.

### Remote troubleshooting

The SSH process must have access to the intended desktop. A headless SSH login,
forwarded X11 display, locked desktop or Windows service session may be unusable
even when shell commands work. Run Pi in the interactive session if necessary.
Use `/computer status` to retry. A failed remote connection blocks operations.
Only an explicit return to a local workspace selects the local desktop.

## License

MIT
