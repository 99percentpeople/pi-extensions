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
| [Windows UI Automation](#windows-ui-automation) | Inspect a checkbox by name, toggle it without moving the mouse, and wait for its state to change. |
| [Read-only browser inspection](#read-only-browser-inspection) | Read tab titles and page structure in a debugging-enabled Chromium profile without running JavaScript in the page. |
| [Remote desktops](#ssh-remote) | Keep Pi on your machine. Desktop actions follow the active remote workspace without installing Pi or a persistent control service on the target. |

## Quick start

Install the extension on the machine running Pi:

```sh
pi install npm:@99percentpeople/pi-computer-use
```

Restart Pi or use `/reload` in an existing session. Local control needs no
SSH plugin. Check the [desktop requirements](#desktop-requirements) on the
machine whose desktop you want to use. If you prefer to run from source, use
`pi -e ./extensions/computer-use/index.ts` from the repository root instead
of installing a second copy.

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
desktop when the indicator is visible. Use **Ctrl+O** in Pi to expand a result
and see the screenshot or full tool response.

For remote use, install [SSH Remote](https://www.npmjs.com/package/@99percentpeople/pi-ssh-remote)
0.8.0 or newer on the Pi host with `pi install npm:@99percentpeople/pi-ssh-remote`.
Alternatively, load both extensions from the same repository checkout:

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
screenshots, UI inspection and input share one session. Successful automatic SSH
probes are silent. Missing capabilities and failures still warn. The status
checkmarks describe platform support; read-only mode still blocks input.

In Pi's TUI, collapsed rows show an action and a short outcome rather than the
full JSON or screenshot. Toggle tool output (default **Ctrl+O**) to expand or
collapse. Expanded images respect Pi's image setting and terminal capabilities.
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
| `/computer view` | Open a session and restrict access to observation until you run `/computer start` |
| `/computer stop` | End the session and cancel pending actions. Subsequent actions stay blocked until you explicitly resume |

A new Pi session starts with automatic access. SSH disconnects and target changes cancel
pending actions and close the indicator. Explicit stop and view-only limits
survive reconnects within the same Pi session. **Read only** in `/99settings`
disables mouse, keyboard and UI Automation input across sessions, including after `/computer start`.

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
  the result and check `focus` before typing.

The banner, glow and arrow remain visible on the controlled desktop during
screenshots. The PNG contains the content underneath them, including when
a region or window overlaps the banner. Closing a session dismisses the
indicator and restores the native cursor. If a lost connection prevents dismissal, the target cleans up after
35 seconds without renewal.

- Windows captures opaque RGB pixels, not a cursor or an alpha mask. The
  default helper verifies exclusion of every indicator layer after the first
  composed frame. Other recording and screen-sharing apps may also omit the
  indicator. If exclusion is unavailable, the screenshot fails with an
  explanation. Marks drawn by the application itself, such as a brush preview,
  remain part of its visible content.
- X11 uses XComposite to render the mapped windows in stacking order,
  skipping the indicator windows. Compositor-specific effects such as
  shadows and background blur may differ from the displayed desktop.
- On macOS 14 and later ScreenCaptureKit filters out the indicator windows.
  Older macOS versions use non-shareable indicator panels.

**Control indicator** is enabled by default in `/99settings`. If it cannot
start, desktop observation and input fail with an error. Disabling the indicator also disables its
Esc shortcut. Use `/computer stop` to exit in that case.

## Desktop requirements

The packaged extension needs no additional npm runtime dependencies. Pi provides
its APIs, TUI and TypeBox. The settings and workspace adapters and synchronous
PNG codec are bundled. Bun is only needed to build from source.

Install the following on the machine whose desktop you want to use. The optional
[Chromium inspector](#read-only-browser-inspection) also needs Node.js 22.4+ there.

| Platform | Requirements |
| --- | --- |
| Linux X11 | System Python 3 at /usr/bin/python3, an authenticated DISPLAY, XRandR, XTEST (libXtst), xdotool, xprop and xwininfo. Non-ASCII typing also uses xmodmap. The indicator uses GTK 3, PyGObject with Cairo for /usr/bin/python3 and X Shape (libXext) with XFixes 4+ and XComposite 0.2+. With the indicator disabled, screenshots use GDK 3 or, if unavailable, ImageMagick `import`. Without a compositor the glow becomes a narrow colored border. Native Wayland is unsupported. |
| Windows | Windows 10 1703+ or 11 with an interactive unlocked desktop, PowerShell, Windows Forms and System.Drawing. UIA needs UIAutomationClient and UIAutomationTypes. The indicator uses WPF. Screenshots with the indicator enabled require Windows 10 version 2004+ and desktop composition. |
| macOS | macOS 10.15+ with Swift from Xcode Command Line Tools, Screen Recording and Accessibility access for the launching app. Use Swift 5.9+ with the macOS 14 SDK or later on macOS 14+. The first Swift run may take longer. |

For Debian or Ubuntu X11, install the desktop dependencies with
`sudo apt install python3 x11-xserver-utils x11-utils xdotool python3-gi python3-gi-cairo gir1.2-gtk-3.0 libxext6 libxtst6 libxfixes3 libxcomposite1`.
The plugin never installs software during detection.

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
automatic offset. For guarded clicks the target window must be visible at
the point. A drag can end outside that window.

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

`durationMs` (1–5000) controls movement time, not how long a button stays
down. `moveSteps` (1–240) sets the number of samples including the final
point, and `easing` selects `linear` or `easeInOut` (default). With only a
duration, the helper targets about 60 samples/second, capped at 240. Actual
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

Use a `drag` **step inside `sequence`** for each straight stroke. It jumps to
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

Use explicit down/move/up steps for a continuous path with bends or holds.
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
- Set `window` on the sequence or a pointer step to use `window.*`. A single
  window guards **all** steps, even if its ID is supplied on a later step.
  Conflicting IDs are rejected before input. A step can override `monitor`
  for its own coordinates, including both ends of a drag. Coordinates use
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

## Keyboard and focus

Use `focus` after clicking a field or changing windows. It returns the current
`window` with its ID and screen bounds, a `focusId`, and available control
metadata in `element`. It leaves the active window unchanged. Replace the
example focus ID with the one returned by the target.

```json
{"action":"focus"}
{"action":"key","key":"Ctrl+A","focusId":"FOCUS_ID"}
{"action":"type","text":"Hello world","focusId":"FOCUS_ID"}
{"action":"key","key":"Tab","focusId":"FOCUS_ID"}
```

- `type` sends up to 1024 UTF-16 units without using the clipboard. LF and
  CRLF send **Enter**. Use multiline text only in a verified multiline editor:
  Enter can submit a form, message or command. Focus is checked again between
  lines, but that cannot undo submission. Use `key` separately for Tab.
  `typeDelayMs` (0–1000) requests a delay between Unicode code points; omit
  for native speed. Focus checks and system scheduling affect actual speed.
  A single type action and a sequence have an estimated 18 s input budget.
  Example: `{"action":"type","text":"first line\nsecond line","typeDelayMs":25,"focusId":"FOCUS_ID"}`.
  The result omits
  the typed text, but tool arguments can persist in Pi history. Avoid secrets.
- `key` sends one key or chord. Combine Ctrl, Shift, Alt and Meta with a letter,
  digit, F1–F12, an arrow, Enter, Escape, Tab, Space, Backspace, Delete,
  Home, End, PageUp or PageDown. Cmd and Win map to Meta. For example,
  `Cmd+A` selects all on macOS and `Shift+Tab` moves focus backwards.
- Use `focusId` or `window` to reject a changed target since your observation.
  Otherwise the target is the current focus when the action begins. The helper
  checks focus again before dispatch. Verify the result after input. If focus
  changes during a long message, some text may have already been sent.
- Windows uses native focus handles and available UI Automation data. macOS
  uses Accessibility. Detected password fields reject `type`. X11 identifies
  the focused X window and its owner. Fields inside one window may share an
  ID, and password detection is unavailable there. X11 temporarily assigns
  Unicode characters to unused keycodes and clears them after each batch.

## Windows UI Automation

`{"action":"inspect","window":"123"}` reads the control tree (200 nodes,
depth 15). Entries include role, name, focus, enabled state and, when available,
`automationId`, bounds, `toggle` or `selected`. Password subtrees are omitted.
Custom-drawn controls may not expose UIA. Labels are untrusted data.

For a visible, enabled control use its current `element` and one of its
`operations`: `invoke` activates the control, `toggle` advances its state,
`select` uses SelectionItemPattern.Select (which can replace the selection).
Supply the foreground window ID. The helper rechecks the control's runtime
identity, name, role, supported operations, toggle/selection state and window
coverage. If anything has changed, inspect again. Do not invent references or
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

- For Chromium, use a dedicated browser profile already listening for local
  DevTools connections. For example, start a test instance on Linux with
  `chromium --remote-debugging-address=127.0.0.1 --remote-debugging-port=9222 --user-data-dir="$(mktemp -d)"`.
  Keep the debugging port private. The plugin does not change your browser,
  enable debugging, or attach to an ordinary non-debug session.
- Use `{"action":"tabs"}` and then `{"action":"dom","tab":"PAGE_ID"}`.
  This returns up to 300 DOM entries with depth, selected attributes and text.
  Script bodies, input values and browser-internal shadow trees are omitted.
  The tree has no viewport mouse coordinates. Use a screenshot for positioning.
  The top document's `:focus` match gets `focused: true` when available.
  Confirm desktop focus separately before typing. Visible page content can
  still be sensitive. Only fixed read-only CDP queries are sent. No JavaScript
  is evaluated in the page.
- The browser helper needs Node 22.4+ on the target. Set
  `PI_COMPUTER_CDP_PORT` in Pi's environment to change the default port 9222.
  On a headless target, `tabs` and `dom` can open a browser-only session
  without a display. Desktop actions still require an interactive desktop.

## Helper lifecycle

During a control or view session, desktop observations, input and PNGs share
one Python, PowerShell or Swift process. A versioned greeting precedes any
request. Requests are serialized; replies have a byte length, including raw
binary PNGs. Each request still checks current desktop state. A successful
sequence reports completed steps, not whether an app acted on each event.
The indicator and its watchdog remain independent. Passive probes outside a
session and Chromium CDP commands use one-shot helpers.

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
and successful connections trigger a non-blocking desktop check. It checks
keyboard, focus, mouse and capture capabilities silently on success without reading
the focused control, sending input or accessing screen pixels.
It does not certify the target application's permissions.

### Windows: same session only

Run Pi locally on the desktop or use a remote shell that already launches
processes inside that same unlocked interactive Windows session. `/computer status`
shows the Windows Session number; the `status` tool result includes `windowsSessionId`.
This is separate from the tool's `idle`, `active` or `stopped` lifecycle.
A normal Windows OpenSSH service shell often runs in Session 0. You can still
use its commands and files, but it cannot control the signed-in desktop. No
bridge, scheduled task, privilege change or session switching is performed.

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
