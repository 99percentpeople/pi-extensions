# Computer Use

[![npm](https://img.shields.io/npm/v/%4099percentpeople%2Fpi-computer-use?label=npm)](https://www.npmjs.com/package/@99percentpeople/pi-computer-use)

Let Pi operate your desktop and show you what changed.

> Draw three lines on the blank canvas, check each stroke, and show me only the changed area.

- Watch the animated pointer while Pi clicks, drags and types.
- Capture a window or region and compare before-and-after screenshots.
- Operate Windows controls directly or inspect a debugging-enabled Chromium tab in read-only mode.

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
| `/computer stop` | Stop and block further access until you resume |

Desktop access starts automatically on first use. Press **Esc** on the controlled desktop to stop while the indicator is visible. **Ctrl+O** expands results and screenshots in Pi.

Supports Windows (same unlocked session), Linux X11 (Python 3) and macOS (Swift). For remote desktops, install [SSH Remote](https://www.npmjs.com/package/@99percentpeople/pi-ssh-remote) 0.8.0 or newer.

[Platform setup, SSH and examples →](https://github.com/99percentpeople/pi-extensions/blob/master/extensions/computer-use/REFERENCE.md)
