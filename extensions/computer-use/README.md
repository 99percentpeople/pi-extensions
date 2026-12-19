# Computer Use

[![npm](https://img.shields.io/npm/v/%4099percentpeople%2Fpi-computer-use?label=npm)](https://www.npmjs.com/package/@99percentpeople/pi-computer-use)

Let Pi operate your desktop and show you what changed.

> Draw three lines on the blank canvas, check each stroke, and show me only the changed area.

- Watch the animated pointer while Pi clicks, drags and types. Pi can choose curved travel or precise straight segments, including continuous polylines.
- Capture a window or region and compare before-and-after screenshots.
- Target different windows in one sequence, including owned Windows panels. Pointer presses check the actual hit; keyboard steps can activate the named window.
- Focus the editor before typing. One `type` targets one field and never transfers remaining characters to another receiver. If focus changes, inspect what arrived before continuing.
- Manage windows and operate inspected UIA, AX or AT-SPI controls without bringing the window to the front. On Windows, `Button` and `ControlType.Button` match the same role. A search marked `scanIncomplete` cannot establish that an item is missing.
- Type long text or use direct editor insertion with optional target-side verification.
- For keyboard input, specify `window` to follow focus inside that window. `focusId` is an optional exact lock. Click, key and sequence results include `focusWindow` and `focusId` when stable. A new dialog needs its own target; never reuse the previous field's ID.
- Pi can choose desktop input, native controls or optional browser operations. With a local CDP debugging port, `action:"browser"` can [find any HTML tag or ARIA role](https://github.com/99percentpeople/pi-extensions/blob/master/extensions/computer-use/REFERENCE.md#read-only-browser-inspection), including on internal pages. `find` returns container previews and link addresses. Use `read` on a container for its text and links, or search inside it. Returned URLs include credentials, query parameters and fragments, which can reach the model and session history. Results are paged (default 50, up to 200, 32 KiB per page); pass `nextOffset` as `offset` to continue. No whole-page DOM dump.
- Browser input and clipboard access are separate opt-ins. For browser input use a `dom:` reference, the foreground `window`, `tab` and a listed `click`, `focus` or `type` operation.

## Quick start

```sh
pi install npm:@99percentpeople/pi-computer-use
```

Run `/reload` in Pi, then `/computer status` to check the target.

| Command | What it does |
| --- | --- |
| `/computer preview` | Preview the indicator without sending input |
| `/computer view` | Observe only |
| `/computer start` | Start or resume control |
| `/computer features` | Show active feature settings, or defaults if idle |
| `/computer start +paste +browserInput` | Open a new session with temporary paste and foreground browser operations enabled |
| `/computer start +clipboardRead +clipboardWrite +paste` | Enable clipboard operations, including reading text into the session |
| `/computer stop` | Stop and block further access until you resume |

Desktop access starts automatically on first use. Press **Esc** on the controlled desktop to stop while the indicator is visible. In Pi, click a result in fullscreen mode to expand its details and screenshots, or use the tool shortcut (default **Ctrl+O**) to toggle all results.

Set defaults in `/99settings` → **Computer Use** → **Permissions**. Scope is fixed at session start; stop before changing it. `clipboardRead`, `clipboardWrite`, `paste` and `browserInput` are off by default. Clipboard `read` exposes text to the model and session history. `status` reports formats only. `copy` replaces the target clipboard with the selection, `paste` uses its existing contents, and `clear` removes all formats. These operations do not return the contents. For supplied text, use `type` with `method: "paste"`, standalone or in a sequence. This needs only `+paste` with keyboard enabled. Feature switches apply to this tool, not other tools or applications.

Supports Linux X11 (AT-SPI required for literal text and controls; no Wayland control), Windows (same unlocked session) and macOS 14+, on x64 and ARM64. For remote desktops, install [SSH Remote](https://www.npmjs.com/package/@99percentpeople/pi-ssh-remote) 0.8.0 or newer.

Install only the main package. On first explicit use (including `/computer status`), Pi fetches the matching version of `@99percentpeople/pi-computer-use-native` from npm, verifies it and caches the bridge. Automatic SSH checks never download or install anything. The target needs no internet access or extra runtime.

Connecting to a server without a desktop is silent. Run `/computer status` or ask Pi to check the desktop to see why it is unavailable. If a desktop is detected, the automatic check can still flag missing capabilities.

[Platform setup, SSH and examples →](https://github.com/99percentpeople/pi-extensions/blob/master/extensions/computer-use/REFERENCE.md)
