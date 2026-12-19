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
`tests/computer-assets.test.ts` simulates npm downloads for all six target
versions of the single native package, with cold and warm SSH caches, offline
reuse, concurrent requests, cancellation, invalid archives and hash mismatches.
No real npm requests are made. `tests/packages.test.ts` checks the actual packed
tarballs for locally built targets, or all six with `PI_TEST_COMPUTER_RELEASE=1`.
`node scripts/publish-computer-native.ts` without flags verifies a complete
stage offline without publishing. Set `PI_TEST_PWSH` to test Windows SSH
bootstrap parsing on another OS.

macOS CI builds and ad hoc signs both native architectures with the Apple
SDK. It checks Mach-O headers and digests, tests RGB encoding offscreen,
and runs local and SSH-style PI1 requests with a revoked lease before any
access to the graphical session. The SSH cache tests use a temporary home.
To run the native subset on
macOS 14+ with Rust and a recent SDK:

```sh
cargo test --locked --manifest-path extensions/computer-use/native/Cargo.toml
bun run --cwd extensions/computer-use build:native
PI_TEST_COMPUTER_MACOS_NATIVE=1 node --import tsx --test --test-name-pattern='native macOS' tests/computer-use.test.ts
```

Only on an isolated, unlocked Mac with Screen Recording, Accessibility and
Input Monitoring permissions, use `PI_TEST_COMPUTER_MACOS_LIVE=1` and
`--test-name-pattern='live isolated macOS'`. Keep the pointer stationary on
the primary display over a static background, at least 64 points from each
edge. This displays the actual indicator, checks focus and capture exclusion,
then revokes the lease. It does not click or type and is not enabled in CI.

Windows CI also builds the native worker, runs Rust tests for PI1 requests,
keyboard and pointer encoding, WTS guards, shared leases and UIA event sinks.
A deliberately wrong session ID tests local and PowerShell-launched binaries,
including UIA requests, without interacting with a desktop. Portable Rust tests
also check the UTF-16 reference format, password subtree exclusion,
bounded traversal, ambiguity, selection and toggle state. The
cache test uses a temporary directory with the real ACL and hash checks. To
run this subset in PowerShell on Windows:

```powershell
cargo test --locked --manifest-path extensions/computer-use/native/Cargo.toml
bun run --cwd extensions/computer-use build:native
$env:PI_TEST_COMPUTER_WIN32_NATIVE = '1'
node --import tsx --test --test-name-pattern='native Windows' tests/computer-use.test.ts
```

Only in a dedicated, unlocked Windows 10 2004+ or Windows 11 test VM, set
`PI_TEST_COMPUTER_WIN32_LIVE=1` and run with `--test-name-pattern='live isolated Windows'`.
The tests display the real HUD and compare pixels under the pointer and banner
in full-monitor, virtual-screen and `captureAfter` PNGs. They also check a
fixed crop, event waits, preview, renewal and
revocation. A separate UIA test opens a temporary WPF window and uses only
its own checkbox, list and button. It checks password omission, stale references,
pre-input rejection, event subscriptions and inline PNGs. The modeless WPF
fixture checks an untitled owned command panel, a same-process sibling and
a covered checkbox without sending any keys or clicks. Let the fixtures
manage focus. Keep the pointer still over a static background on the primary
display at least 64 pixels from its edges. Use a virtual desktop under 25 MP.
These live tests are not enabled in CI. Windows CI tests RGB encoding with an
offscreen bitmap instead, without accessing desktop pixels. Its native tests
also exercise selection replacement, exact content and Undo on their own
hidden Edit and RichEdit controls without focusing them. The Linux release job cross-builds
Windows x64 and ARM64 with LLVM-MinGW and verifies the PE headers and digests
in the staged package; it does not run either Windows executable. Both native
build and npm staging reject references to known external compiler runtimes
such as `libunwind.dll`. To audit imports after changing toolchains, run
`llvm-readobj --coff-imports extensions/computer-use/native/bin/win32-*/pi-computer.exe`
and check that only Windows system libraries are required.

The **separate** `PI_TEST_COMPUTER_WIN32_TYPING=1` test sends real keystrokes.
Run only in a dedicated, unlocked Windows VM with no other foreground apps,
using `--test-name-pattern='live isolated Windows: type reaches'`. It opens a
fresh RichEdit and Edit fixture in turn, pins window and focus, and checks
selection replacement and exact text hashes after short, ASCII, 81-character
mixed, 12-line (two requests) and emoji samples. It requires `replaceSelection`
for each default-speed sample, then `sendInput` for explicitly paced text.
It also checks Tab/Shift+Tab focus changes, refusal of a stale pin and a
window-scoped sequence that follows focus into a second edit control. The
second control schedules a dirty marker during keyboard preparation, then
changes the document title to verify that only the marker is tolerated without
an independently pinned document and selected tab. Portable tests cover guarded
title changes, loss of either identity, stable receiver sampling, and collection
searches that cannot establish absence. Use synthetic controls and capabilities,
not process-name fixtures or program-specific shortcuts.
Run separately with the desired IME states; the test never changes the IME.
Portable Rust tests inspect the actual Windows keyboard packets without sending
anything. The default JS tests check the same input across the PI1 boundary.

For clipboard tests use **only a disposable, unlocked Windows VM** with
clipboard sharing, history and synchronization disabled, no other foreground
apps and an empty clipboard. These tests replace and clear the real clipboard.
Never read, overwrite or clear a personal clipboard as setup or cleanup.
`cargo test --locked --manifest-path extensions/computer-use/native/Cargo.toml native_clipboard_round_trip -- --ignored`
checks Win32 locks, synthesized text formats and exact RTF restoration without
sending input. Separately set `PI_TEST_COMPUTER_WIN32_PASTE=1` and use
`--test-name-pattern='live isolated Windows: temporary paste'` to test real
Ctrl+V into Edit and RichEdit through both sequence and standalone paths.
Portable Rust tests simulate version changes, competing owners and rollback.

Rust tests exercise read-only CDP against an isolated loopback fixture. They
check fixed methods and selectors, error redaction, URL component preservation,
click target revalidation, stale container references, result budgets, password
field omission, editable and shadow trees, and HTTP redirect rejection.
The separate Linux headless test starts its own temporary Chromium profile on
an ephemeral port. It exercises the real binary with an empty `PATH`, local
PI1 and both SSH-style transports, without an X server or Node on the target.
It tests tag and ARIA queries, scoped reads, relative links, Unicode text
fragments and all 225 results across both row- and byte-limited pages.
Set `PI_TEST_CHROMIUM` to use an executable other than `chromium`.

```sh
bun run --cwd extensions/computer-use build:native
PI_TEST_COMPUTER_CDP=1 node --import tsx --test --test-name-pattern='live isolated Chromium' tests/computer-use.test.ts
```

On Linux, the optional live desktop test needs Xvfb, Openbox, Chromium,
xmessage, xinput, xdotool, x11-utils, ImageMagick, a private D-Bus session
and AT-SPI (at-spi2-core, with accessibility enabled for the test applications).
The GTK fixture also needs Python 3 with PyGObject and GTK 3; these are test
references, not dependencies of the desktop bridge. Use an
isolated X server because the test moves, clicks, drags and types. It creates
a temporary browser profile and page, then checks bounded `browser find` results after clicking
through the indicator. It also checks double-click events, multi-point drags,
instant and smooth moves, mixed keyboard sequences, Unicode text, shortcut
handling, keymap restoration, DOM focus, rejection after a focus switch,
shared pointer tracking after manual movement, capture of the application behind
the visible banner without unmapping any indicator window (using `xev`), button
release after pressing Esc during a drag, and indicator cleanup on tool stop
and agent completion. The GTK test checks window management, native Unicode
insertion, X11 clipboard ownership, password exclusion and stale references.
The GTK and Chromium fixtures check focus hints from real clicks, keyboard
shortcuts and sequences against the resulting field or a separate `focus`.
The GTK fixture uses the isolated display's clipboard: it replaces, reads and
clears synthetic text, checks format flags and repeated selection copies,
verifies existing and temporary sequence pastes, and rejects password targets.
Do not enable these tests on a personal desktop.
A second GTK fixture overlaps two windows. It checks covered native controls,
blocked pointer clicks, activation permissions, stale focus and exact text
in each editor after a multi-window sequence.
The foreground CDP test uses a temporary profile and custom window class. It
checks a same-title background tab, internal new-tab discovery, covered and
stale elements, ARIA buttons outside the tab order, nested open shadow roots,
exact insertion and redaction.
To test the transparent glow, start `xcompmgr -n` inside the same Xvfb session
before running the test.

The Rust unit tests do not
require a display. The live suite uses `RemoteProcessRunner` with a temporary
home to exercise shell deployment, checksums, preview, renewal and dismissal
on both one-shot and duplex paths. It also tests that killing the HUD revokes
input even if the socket file survives, plus real X11 and Chromium interactions. Keep `-noreset` if
running without a window manager, since Xvfb otherwise resets the pointer each
time its last client disconnects.

```sh
cargo test --locked --manifest-path extensions/computer-use/native/Cargo.toml
bun run --cwd extensions/computer-use build:native
PI_TEST_COMPUTER_X11=1 xvfb-run -a -s '-screen 0 1280x900x24 -noreset -nolisten tcp' \
  dbus-run-session -- sh -c 'openbox >/dev/null 2>&1 & node --import tsx --test --test-name-pattern="live isolated X11|physical pointer and AI" tests/computer-use.test.ts'
```
