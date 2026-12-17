# tests — automated test suites

Unit and integration tests run with Node's built-in test runner (`node --test`
via `tsx`). The repo root wires them up:

```bash
bun run check            # privacy scan + lint (tsc) + all unit tests
bun run test             # unit tests only
bun run test:integration # Windows integration tests (see below)
```

## Layout

- `*.test.ts` — unit tests. Most use fake SSH executors, in-memory harnesses,
  and pure-function assertions. `ssh-remote.test.ts` also runs a localhost
  OpenSSH background-control matrix when key-authenticated localhost SSH is
  available; it skips automatically otherwise. The suite covers adapters,
  OpenSSH multiplexing and task leases, persistent ssh2 channels, recursive
  ProxyJump/config compatibility, path mapping, session state, provider
  routing, transport-loss cleanup, Unix pipe/PTY signals, and Windows process
  tree command generation. `pwsh-adapter.test.ts` covers bounded exit/close,
  timeout, abort, taskkill failure/hang, cwd error classification, partial
  output, and race handling;
  Windows CI also executes its real inherited-stdio regression fixture and the
  real local PowerShell/taskkill tree test in `ssh-remote.test.ts`.
- `ssh-remote-windows-integration.test.ts` — integration tests against a real
  Windows host over OpenSSH. They are **skipped automatically** when no host
  is configured, so `bun run check` stays safe in CI.

## Test data privacy

Use fixed fictional users, paths, hosts, emails, and documentation-reserved IP
ranges in committed tests and examples. Never paste local SSH configuration or
machine-specific values into a fixture. `bun run check:privacy` scans tracked
and unignored files under `tests/` and `e2e/` without printing matched values;
it is also the first stage of `bun run check`.

## Windows integration tests

Enable them with environment variables:

| Variable | Required | Description |
| --- | --- | --- |
| `PI_SSH_TEST_HOST` | yes | SSH alias or `user@host`; optionally `user@host:path` to select the remote cwd |
| `PI_SSH_TEST_SHELL` | no | `auto` (default — probes bash → pwsh → powershell), `pwsh`, `powershell`, `bash` |

```bash
PI_SSH_TEST_HOST=user@host PI_SSH_TEST_SHELL=pwsh bun run test:integration
```

The suite covers: adapter probing and workspace inspection; unicode, CRLF and
binary file round trips; fileExists/access; listDirectory, findEntries and
grep (literal/regex/glob/single-file); runShell exit codes, stdout streaming,
unicode output and the no-options call path; the gzip transport for long
commands; stderr CLIXML cleanliness; and timeout aborts. A scratch directory
(`pi-ssh-integration` under the remote user's home) is created and cleaned up
automatically.

For a standalone end-to-end smoke script (no test runner, 36 checks, exit
codes), see [e2e/README.md](../e2e/README.md).

## Computer Use

The default suite tests geometry, desktop routing, explicit and automatic
session starts, indicator failures, tool stop, agent completion, Esc, SSH
disconnects, view-only limits and capture storage with fake desktops.
Native macOS and Windows tests compile the platform helpers without taking
screenshots or moving the mouse. Windows also tests drag event order, session
binding, lock, disconnection and desktop changes with stubbed native imports. Set `PI_TEST_PWSH` to a PowerShell executable to run
the Windows parser, compiler and input simulation tests on another OS.

Only in a dedicated, unlocked Windows 10 2004+ or Windows 11 test VM, set
`PI_TEST_COMPUTER_WIN32_LIVE=1` and run with `--test-name-pattern='live isolated Windows'`.
The tests display the real HUD. The default PowerShell backend compares pixels
under the pointer and banner in full-monitor, virtual-screen and `captureAfter`
PNGs. Keep the pointer still over a static background on the primary
display at least 64 pixels from its edges. Use a virtual desktop under 25 MP.
These live tests are not enabled in CI. Windows CI tests RGB encoding with an
offscreen bitmap instead, without accessing desktop pixels.

On Linux, the optional live test needs Xvfb, Openbox, Chromium, xmessage, xinput, ImageMagick `convert` and `import` (independent test references only), and the
[X11 helper dependencies](../extensions/computer-use/README.md). Use an
isolated X server because the test moves, clicks, drags and types. It creates
a temporary browser profile and page, then verifies the DOM after clicking
through the indicator. It also checks double-click events, multi-point drags,
instant and smooth moves, mixed keyboard sequences, Unicode text, shortcut
handling, keymap restoration, DOM focus, rejection after a focus switch,
shared pointer tracking after manual movement, capture of the application behind
the visible banner without unmapping any indicator window (using `xev`), button
release after pressing Esc during a drag, and indicator cleanup on tool stop
and agent completion.
To test the transparent glow, start `xcompmgr -n` inside the same Xvfb session
before running the test.

```sh
PI_TEST_COMPUTER_X11=1 xvfb-run -a sh -c 'openbox >/dev/null 2>&1 & node --import tsx --test tests/computer-use.test.ts'
```
