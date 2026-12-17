import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { EventEmitter, once } from "node:events";
import { mkdtemp, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { test } from "node:test";
import { PNG } from "pngjs";
import { fileURLToPath, pathToFileURL } from "node:url";
import { validateToolArguments } from "@earendil-works/pi-ai";
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import computer from "../extensions/computer-use/index.ts";
import { Takeover } from "../extensions/computer-use/overlay.ts";
import { perform, type Args } from "../extensions/computer-use/computer.ts";
import { approach, coordinate, geometry, travel, type Desktop, type Focus } from "../extensions/computer-use/coordinates.ts";
import { chord, literal } from "../extensions/computer-use/keyboard.ts";
import { createTarget, resolveTarget } from "../extensions/computer-use/transport.ts";
import { RemoteProcessRunner } from "../extensions/ssh-remote/src/transport/client.ts";
import { registerWorkspaceExec, SSH_EXEC_REQUEST } from "../extensions/ssh-remote/src/workspace/exec.ts";

test("live isolated X11: capture, drag, focus, keyboard and Chromium DOM", {
  skip: process.env.PI_TEST_COMPUTER_X11 !== "1" || process.platform !== "linux", timeout: 45_000,
}, async t => {
  const dir = await mkdtemp(join(tmpdir(), "computer-use-"));
  const original = process.env.PI_COMPUTER_CDP_PORT;
  const page = join(dir, "example.html");
  await writeFile(page, `<!doctype html><title>Pi desktop test</title>
    <button style="position:fixed;inset:0" onmousemove="moves.add(event.screenX)"
      onclick="this.textContent='Clicked '+moves.size">Click me</button>
    <textarea id="entry"></textarea>
    <output></output><span></span><p id="stats"></p>
    <script>
      const moves = new Set()
      document.getElementById('entry').oninput = e => document.querySelector('output').textContent = e.target.value.split(String.fromCharCode(10)).join('|')
      let down, downs=0, ups=0, doubles=0
      const stats = () => document.querySelector('#stats').textContent = 'Down '+downs+' Up '+ups+' Double '+doubles
      document.onmousedown = e => { down = performance.now(); downs++; stats(); if (e.shiftKey && e.ctrlKey) document.querySelector('output').textContent = 'Modified' }
      document.onmouseup = () => { ups++; stats() }
      document.ondblclick = () => { doubles++; stats() }
      document.onmousemove = e => {
        if (e.buttons === 1 && performance.now() - down >= 120) document.querySelector('span').textContent = 'Held'
      }
    </script>
    <input type="password" value="omitted-from-dom"><textarea>omitted-from-dom</textarea>`);
  const browser = spawn("chromium", ["--no-first-run", "--no-default-browser-check", "--disable-background-networking",
    "--remote-debugging-port=0", "--user-data-dir=" + dir, "--disable-dev-shm-usage", "--disable-gpu",
    "--window-size=800,700", pathToFileURL(page).href], { stdio: "ignore" });
  t.after(async () => {
    if (original === undefined) delete process.env.PI_COMPUTER_CDP_PORT;
    else process.env.PI_COMPUTER_CDP_PORT = original;
    if (browser.exitCode === null && browser.signalCode === null) {
      const closed = once(browser, "exit");
      browser.kill();
      await closed;
    }
    await rm(dir, { recursive: true, force: true, maxRetries: 5 });
  });
  const target = createTarget(undefined, true);
  t.after(() => target.close?.());
  const indicator = new Takeover();
  t.after(() => indicator.close());
  const invoke = (args: Args) => perform(target, args, t.signal, d => indicator.show(target, d, t.signal), indicator);
  for (let i = 0; i < 60; i++) {
    const port = await readFile(join(dir, "DevToolsActivePort"), "utf8").catch(() => "");
    if (port) {
      process.env.PI_COMPUTER_CDP_PORT = port.split("\n")[0];
      break;
    }
    assert.equal(browser.exitCode, null, "Chromium failed to start");
    await delay(150);
  }
  assert.notEqual(process.env.PI_COMPUTER_CDP_PORT, original);
  let win;
  for (let i = 0; !win && i < 20; i++) {
    const state = (await invoke({ action: "windows" })).data as Desktop;
    win = state.windows?.find(w => w.title.includes("Pi desktop test"));
    if (!win) await delay(150);
  }
  assert.ok(win);
  const { tabs } = (await invoke({ action: "tabs" })).data as { tabs: { title: string; id: string }[] };
  const tab = tabs.find(p => p.title.includes("Pi desktop test"))!.id;
  const dom = async () => JSON.stringify((await invoke({ action: "dom", tab })).data);
  const before = await dom();
  assert.match(before, /Click me/);
  assert.doesNotMatch(before, /omitted-from-dom/);
  const full = await invoke({ action: "screenshot" });
  assert.ok(full.png);
  const window = win.id;
  const shot = await invoke({ action: "screenshot", window });
  assert.equal(shot.png?.readUInt32BE(16), win.width);
  const crop = await invoke({ action: "screenshot", scope: "region", window,
    x: "window.x + 10", y: "window.y + 20", width: 60, height: 40 });
  assert.equal(crop.png?.readUInt32BE(16), 60);
  const center = { window, x: "window.centerX", y: "window.centerY" };
  const moved = await invoke({ action: "move", ...center, x: "window.centerX - 200" });
  assert.deepEqual((moved.data as any).cursor, { x: win.x + Math.floor(win.width / 2) - 200, y: win.y + Math.floor(win.height / 2) });
  // The AI cursor is now above the button. The real click must reach Chromium.
  assert.match(execFileSync("xwininfo", ["-root", "-tree"], { encoding: "utf8" }), /Pi Computer Use HUD/);
  const checked = await invoke({ action: "click", ...center, verifyChange: true, diffOnly: true,
    captureAfter: { window, x: "window.x + 10", y: "window.y + 160", width: 620, height: 380 }, settleMs: 250 });
  assert.ok((checked.data as any).changed);
  assert.ok(checked.png);
  assert.equal(checked.png.readUInt32BE(16), (checked.data as any).changeBounds.width);
  const stable = await invoke({ action: "waitUntil", condition: "stable", intervalMs: 70, stableMs: 120,
    captureAfter: { window, x: "window.x + 10", y: "window.y + 160", width: 620, height: 380 } });
  assert.equal((stable.data as any).matched, true);
  assert.match(await dom(), /Clicked (?:[3-9]|\d{2,})/);
  const focus = (await invoke({ action: "focus" })).data as Focus;
  assert.equal(focus.window.id, window);
  await invoke({ action: "key", key: "Tab", window, focusId: focus.focusId });
  const appeared = await invoke({ action: "waitUntil", condition: "window", title: "pi desktop test" });
  assert.equal((appeared.data as any).window.id, window);
  const nodes = JSON.parse(await dom()).nodes;
  assert.equal(nodes.find((node: { focused?: boolean }) => node.focused)?.id, "entry");
  const input = (await invoke({ action: "focus" })).data as Focus;
  await assert.rejects(invoke({ action: "type", text: "wrong", focusId: "stale" }), /Focus changed/);
  const keymap = execFileSync("xmodmap", ["-pke"]);
  const typed = await invoke({ action: "type", text: "Hello 中文 + $() 😀", focusId: input.focusId });
  assert.deepEqual(execFileSync("xmodmap", ["-pke"]), keymap);
  assert.doesNotMatch(JSON.stringify(typed.data), /Hello/);
  assert.match(await dom(), /Hello 中文 \+ \$\(\) 😀/);
  await invoke({ action: "key", key: "Ctrl+A", window });
  await invoke({ action: "type", text: "Replacement", window });
  assert.match(await dom(), /Replacement/);
  assert.doesNotMatch(await dom(), /Hello/);
  const mixed = await invoke({ action: "sequence", window, steps: [
    { action: "key", key: "Ctrl+A", focusId: input.focusId },
    { action: "type", text: "Sequence 中文" },
  ] });
  assert.equal((mixed.data as any).completed, 2);
  assert.match(await dom(), /Sequence 中文/);
  await invoke({ action: "key", key: "Ctrl+A", window });
  await invoke({ action: "type", text: "Line1\r\n中文2", typeDelayMs: 18, window, focusId: input.focusId });
  assert.match(await dom(), /Line1\|中文2/);
  await assert.rejects(invoke({ action: "sequence", window, steps: [
    { action: "wait", ms: 20 },
    { action: "type", text: "wrong", focusId: "stale" },
    { action: "type", text: "unexpected" },
  ] }), /Step 2: Focus changed/);
  assert.doesNotMatch(await dom(), /wrong|unexpected/);
  const lease = indicator.lease;
  await invoke({ action: "key", key: "Escape", window });
  assert.equal(indicator.lease, lease);
  await invoke({ action: "scroll", ...center, delta: 1 });
  await invoke({ action: "doubleclick", ...center });
  assert.match(await dom(), /Down 3 Up 3 Double 1/);
  await invoke({ action: "sequence", window, steps: [
    { action: "move", mode: "instant", x: "window.centerX + 100", y: "window.centerY" },
    { action: "doubleclick" },
  ] });
  assert.match(await dom(), /Down 5 Up 5 Double 2/);
  const dragged = await invoke({ action: "sequence", window, captureAfter: true, steps: [
    { action: "mousedown", x: center.x, y: center.y, mode: "instant", modifiers: ["shift", "ctrl"] },
    { action: "wait", ms: 150 },
    { action: "move", x: "cursor.x - 120", y: "cursor.y", durationMs: 220, moveSteps: 14, easing: "linear" },
    { action: "move", x: 80, y: 150, mode: "instant" },
    { action: "mouseup" },
  ] });
  assert.equal(dragged.png?.readUInt32BE(16), win.width);
  assert.deepEqual((dragged.data as any).cursor, { x: 80, y: 150 });
  assert.match(await dom(), /Down 6 Up 6 Double 2/);
  assert.match(await dom(), /Held/);
  assert.match(await dom(), /Modified/);
  assert.doesNotMatch(execFileSync("xinput", ["query-state", "Virtual core XTEST keyboard"], { encoding: "utf8" }), /key\[\d+\]=down/);
  await delay(100);
  assert.match(execFileSync("xwininfo", ["-root", "-tree"], { encoding: "utf8" }), /40x40\+60\+130/);
  await indicator.close();
  await delay(100);
  assert.doesNotMatch(execFileSync("xwininfo", ["-root", "-tree"], { encoding: "utf8" }), /Pi Computer Use HUD/);

  // Force a real focus switch between the initial query and native dispatch.
  let popup;
  try {
    await assert.rejects(perform(target, { action: "type", text: "wrong", window }, t.signal, async () => {
      popup = spawn("xmessage", ["-title", "Focus switch", "Test"], { stdio: "ignore" });
      execFileSync("xdotool", ["search", "--sync", "--onlyvisible", "--name", "^Focus switch$", "windowfocus", "--sync"],
        { timeout: 3000 });
    }), /Focus changed/);
  } finally {
    popup?.kill();
  }
});

const desktop: Desktop = {
  monitors: [
    { id: "left", primary: false, x: -1280, y: -300, width: 1280, height: 800 },
    { id: "main", primary: true, x: 0, y: 0, width: 1920, height: 1080 },
  ],
  windows: [{ id: "123", title: "Editor", x: -400, y: 100, width: 800, height: 300 }],
  cursor: { x: 50, y: 110 }, capture: true, listWindows: true, mouse: true, keyboard: true, focusAvailable: true, uia: true, notes: [],
};

test("screen coordinates preserve monitor origins, window crops and absolute input", () => {
  assert.deepEqual(geometry(desktop, {}).capture(), { x: 0, y: 0, width: 1920, height: 1080 });
  assert.deepEqual(geometry(desktop, { scope: "all" }).capture(), { x: -1280, y: -300, width: 3200, height: 1380 });
  assert.deepEqual(geometry(desktop, { monitor: "left" }).capture(), { x: -1280, y: -300, width: 1280, height: 800 });
  assert.deepEqual(geometry(desktop, { window: "123" }).capture(), { x: -400, y: 100, width: 800, height: 300 });
  assert.deepEqual(geometry(desktop, { window: "123", x: 30, y: 70 }).point(), { x: 30, y: 70 });
  const g = geometry(desktop, {
    window: "123", monitor: "left", x: "window.x + 3 * (5 + 1)", y: "monitor.bottom - 350",
    width: "window.width / 2", height: 90,
  });
  assert.deepEqual(g.capture(), { x: -382, y: 150, width: 400, height: 90 });
  assert.deepEqual(geometry(desktop, { x: "screen.right - 1", y: "cursor.y+2" }).point(), { x: 1919, y: 112 });
  assert.deepEqual(geometry({ ...desktop, windows: [{ ...desktop.windows![0], x: -1400 }] },
    { window: "123" }).capture(), { x: -1280, y: 100, width: 680, height: 300 });
});

test("geometry rejects stale windows, gaps, invalid sizes and unsafe expressions", () => {
  assert.throws(() => geometry(desktop, { window: "stale" }), /Window not visible/);
  assert.throws(() => geometry(desktop, { monitor: "stale" }), /Unknown monitor/);
  assert.throws(() => geometry(desktop, { scope: "window" }).capture(), /window ID/);
  assert.throws(() => geometry(desktop, { x: -5, y: 700 }).point(), /outside/);
  assert.throws(() => geometry(desktop, { x: 1920, y: 0 }).point(), /outside/);
  assert.throws(() => geometry(desktop, { x: 1, y: 3, width: 0, height: 4 }).capture(), /Invalid region/);
  assert.throws(() => geometry(desktop, { x: 1919, y: 0, width: 50, height: 50 }).capture(), /outside/);
  assert.throws(() => geometry(desktop, { scope: "monitor", x: 3 }).capture(), /region scope/);
  for (const v of ["1/0", "1 2", "(", "window.x", "constructor.name", "Math.random()", "1;2", "1e7",
    "a".repeat(130), 2.2, NaN, "1+"]) {
    assert.throws(() => coordinate(v, new Map(), "x"), /Invalid x/);
  }
});

function harness() {
  const bus = new EventEmitter();
  const hooks = new EventEmitter();
  const notices: string[] = [];
  let tool: any, command: any;
  const ctx = {
    cwd: "/local/workspace", hasUI: true,
    ui: {
      notify: (text: string) => { notices.push(text); hooks.emit("notified"); },
      confirm: async () => assert.fail("Computer Use must not request approval"),
    },
  };
  const pi = {
    events: bus, on: hooks.on.bind(hooks),
    registerCommand(name: string, def: unknown) { if (name === "computer") command = def; },
    registerTool(t: unknown) { tool = t; },
  } as unknown as ExtensionAPI;
  computer(pi);
  return {
    bus, hooks, notices, pi, ctx, tool,
    start() { hooks.emit("session_start", {}, ctx); },
    end: () => Promise.all(hooks.listeners("agent_end").map(listener => listener())),
    run: (args: Args, id = "id", cancel?: AbortSignal) => tool.execute(id, args, cancel, undefined, ctx),
    command: (mode: string) => command.handler(mode, ctx),
    shutdown: async () => { await Promise.all(hooks.listeners("session_shutdown").map(listener => listener())); },
  };
}

test("short eased approaches skip tiny displacements and virtual desktop gaps", () => {
  assert.equal(approach(desktop, { x: 51, y: 110 }), undefined);
  const motion = approach(desktop, { x: 1100, y: 110 })!;
  assert.deepEqual(motion.from, desktop.cursor);
  assert.ok(motion.frames.length > 6 && motion.frames.length <= 57);
  const xs = motion.frames.map(p => p.x);
  assert.ok(xs.every((x, i) => x > (xs[i - 1] ?? 50) && x < 1100));
  assert.ok(xs[1] - xs[0] < xs[6] - xs[5]);
  assert.ok(xs.at(-1)! - xs.at(-2)! < xs[6] - xs[5]);
  const cross = approach({ ...desktop, cursor: { x: 1100, y: 110 } }, { x: -90, y: -250 })!;
  assert.ok(cross.frames.some(p => p.x < 0 && p.y < 0));
  assert.ok(cross.frames.every(p => p.x < 0 || p.y >= 0));
});

test("the AI tip turns into the direction of travel and settles before a quick click", () => {
  const from = { x: 600, y: 500 };
  for (const [x, y, heading] of [[900, 500, 135], [600, 800, -135], [300, 500, -45], [600, 200, 45]]) {
    const slow = approach(desktop, { x, y }, from)!;
    const fast = approach(desktop, { x, y }, from, "quick")!;
    assert.ok(fast.frames.length < slow.frames.length && fast.frames.length <= 19);
    for (const { frames } of [fast, slow]) {
      assert.equal(frames[Math.floor(frames.length / 2)].angle, heading);
      assert.ok(frames.every(p => Math.abs(p.angle) <= Math.abs(heading)));
      assert.ok(Math.abs(frames[0].angle) < 35);
      assert.equal(frames.at(-1)!.angle, frames[0].angle);
    }
  }
  assert.equal(approach(desktop, from, from, "quick"), undefined);
});

test("keyboard input separates literal text from single whitelisted chords", () => {
  assert.equal(literal("中文 + {Enter} $() 😀"), "中文 + {Enter} $() 😀");
  assert.equal(literal("a\r\nb\n"), "a\nb\n");
  for (const text of ["", "text\r", "\t", "\x00", "\ud801", "x".repeat(1025)]) {
    assert.throws(() => literal(text), /1–1024/);
  }
  assert.deepEqual(chord("Control + Shift + a"), {
    windows: [17, 16, 65], mac: { code: 0, modifiers: ["ctrl", "shift"] }, x11: "ctrl+shift+a",
  });
  assert.equal(chord("Cmd+Left").mac.code, 123);
  assert.equal(chord("Option+F12").x11, "alt+F12");
  assert.deepEqual(chord("Delete").windows, [46]);
  assert.deepEqual(chord("Return"), chord("Enter"));
  for (const key of ["", "Ctrl", "ctrl+control+a", "Ctrl+A+B", "cmd++", "Tab Enter", "F13", "--window", "a;exit"]) {
    assert.throws(() => chord(key), /shortcut/);
  }
});

function mockRemote(requests: any[], errors: Record<string, string> = {}) {
  let position = desktop.cursor!;
  const indicators = new Map<string, () => void>();
  const client = {
    async run(command: string, options: any) {
      if (command === "uname -s") options.onStdout(Buffer.from("Linux\n"));
      else if (command.startsWith("touch -c ")) {
        assert.ok(indicators.has(command.slice("touch -c /tmp/pi-computer-".length)));
      } else if (command.startsWith("mkdir ")) {
        assert.ok(command.endsWith("/stop"));
        const id = command.slice("mkdir /tmp/pi-computer-".length, -5);
        assert.match(id, /^[a-f0-9]{32}$/);
        indicators.get(id)!();
        indicators.delete(id);
      } else if (command === "node --input-type=commonjs -") {
        const payload = options.input.toString().match(/Buffer\.from\("([^"]+)", "base64"\)/)[1];
        requests.push(JSON.parse(Buffer.from(payload, "base64").toString()));
        options.onStdout(Buffer.from("{}"));
      } else {
        assert.equal(command, "/usr/bin/python3 -I -");
        const payload = options.input.toString().match(/b64decode\("([^"]+)"\)/)[1];
        const request = JSON.parse(Buffer.from(payload, "base64").toString());
        requests.push(request);
        const { action } = request;
        if (errors[action]) {
          options.onStderr(Buffer.from(errors[action]));
          return { exitCode: 1, stdout: Buffer.alloc(0), stderr: Buffer.alloc(0) };
        }
        if (action === "overlay") {
          assert.equal(command, "/usr/bin/python3 -I -");
          assert.equal(request.remote, true);
          assert.equal(request.monitors[0].x, -1280);
          assert.equal(request.artwork, undefined);
          assert.deepEqual(request.start, request.preview ? { x: 960, y: 86 } : position);
          const dismissed = Promise.withResolvers<void>();
          indicators.set(request.lease, dismissed.resolve);
          options.onStdout(Buffer.from("PI-HU"));
          options.onStdout(Buffer.from("D-READY\n"));
          request.escape = () => {
            options.onStdout(Buffer.from("PI-HUD-E"));
            options.onStdout(Buffer.from("SC\n"));
            dismissed.resolve();
          };
          await Promise.race([dismissed.promise, once(options.signal, "abort")]);
          requests.push({ action: options.signal.aborted ? "killed" : "closed" });
        } else if (action === "focus") {
          const focused = { window: desktop.windows![0], focusId: "fake-1", element: { role: "Edit" } };
          options.onStdout(Buffer.from(JSON.stringify({ ...desktop, focused })));
        } else if (action === "type" || action === "key") {
          assert.equal(request.focusId, "fake-1");
          options.onStdout(Buffer.from(JSON.stringify({ sent: true })));
        } else if (action === "screenshot") {
          const png = Buffer.alloc(24);
          Buffer.from("89504e470d0a1a0a", "hex").copy(png);
          png.writeUInt32BE(request.width, 16);
          png.writeUInt32BE(request.height, 20);
          options.onStdout(png);
        } else {
          for (const step of request.steps ?? [request]) {
            if (step.x !== undefined) position = { x: step.x, y: step.y };
          }
          options.onStdout(Buffer.from(JSON.stringify(
            action === "status" || action === "windows" ? { ...desktop, cursor: position } : { cursor: position, completed: request.steps?.length },
          )));
        }
      }
      return { exitCode: 0, stdout: Buffer.alloc(0), stderr: Buffer.alloc(0) };
    },
    async runChecked() { throw new Error("unexpected runChecked"); },
  };
  return {
    kind: "active" as const, client, session: { target: "devbox" },
    moveMouse(x: number, y: number) { position = { x, y }; },
    workspace: { platform: "unix" as const, shell: "sh" as const, cwd: "/srv/project", home: "/home/deploy" },
  };
}

test("tool start and stop share one indicator across observations and input, then return to idle", async t => {
  const h = harness();
  t.after(h.shutdown);
  const requests: any[] = [];
  const remote = mockRemote(requests);
  registerWorkspaceExec(h.pi, () => remote);
  const actions = () => requests.map(r => r.action);
  const status = await h.run({ action: "status" });
  assert.equal(status.details.session, "idle");
  assert.deepEqual(actions(), ["status"]);
  const [start, again] = await Promise.all([h.run({ action: "start" }), h.run({ action: "start" })]);
  assert.equal(start.details.session, "active");
  assert.equal(start.details.indicator, true);
  assert.deepEqual(again.details, start.details);
  assert.deepEqual(actions(), ["status", "status", "overlay"]);
  const lease = requests.at(-1).lease;
  await h.run({ action: "windows" });
  await h.run({ action: "inspect", window: "123" });
  await h.run({ action: "tabs" });
  await h.run({ action: "dom", tab: "page" });
  await h.run({ action: "screenshot", window: "123" });
  await h.run({ action: "click", x: 123, y: 45 });
  await h.run({ action: "key", key: "Enter" });
  const leased = requests.filter(r => r.lease);
  assert.deepEqual(leased.map(r => r.action), ["overlay", "inspect", "screenshot", "click", "key"]);
  assert.ok(leased.every(r => r.lease === lease));
  const stopped = await h.run({ action: "stop" });
  assert.equal(stopped.details.session, "idle");
  assert.equal(stopped.details.indicator, false);
  assert.equal(actions().at(-1), "closed");
  await h.run({ action: "stop" });
  await h.end();
  assert.equal(actions().filter(a => a === "closed").length, 1);
  await h.run({ action: "tabs" });
  assert.deepEqual(actions().slice(-3), ["status", "overlay", "tabs"]);
  assert.notEqual(requests.at(-2).lease, lease);
  const queued = h.run({ action: "key", key: "Enter" });
  await Promise.all([h.end(), assert.rejects(queued, /changed/)]);
  assert.equal(actions().at(-1), "closed");
});

test("an explicit start probes without visuals and a preview cannot lend its lease to a session", async t => {
  const temp = await mkdtemp(join(tmpdir(), "computer-settings-"));
  t.after(() => rm(temp, { recursive: true, force: true }));
  await writeFile(join(temp, "99extensions.json"), JSON.stringify({ "computer-use": { visuals: false } }));
  const old = process.env.PI_CODING_AGENT_DIR;
  const h = (() => {
    process.env.PI_CODING_AGENT_DIR = temp;
    try { return harness(); } finally {
      if (old === undefined) delete process.env.PI_CODING_AGENT_DIR;
      else process.env.PI_CODING_AGENT_DIR = old;
    }
  })();
  t.after(h.shutdown);
  const requests: any[] = [];
  const errors: Record<string, string> = { status: "No DISPLAY" };
  const remote = mockRemote(requests, errors);
  registerWorkspaceExec(h.pi, () => remote);
  await assert.rejects(h.run({ action: "start" }), /No DISPLAY/);
  delete errors.status;
  assert.equal((await h.run({ action: "status" })).details.session, "idle");
  await h.command("preview");
  const session = await h.run({ action: "start" });
  assert.equal(session.details.indicator, false);
  assert.deepEqual(requests.map(r => r.action), ["status", "status", "status", "overlay", "closed", "status"]);
  await h.run({ action: "screenshot" });
  assert.equal(requests.at(-1).lease, undefined);
  errors.status = "No DISPLAY";
  await assert.rejects(h.command("start"), /No DISPLAY/);
  await assert.rejects(h.run({ action: "screenshot" }), /stopped/);
});

test("indicator startup failure blocks access, while a headless CDP session cannot bypass desktop startup", async t => {
  const h = harness();
  t.after(h.shutdown);
  const requests: any[] = [];
  const errors: Record<string, string> = { overlay: "cannot display banner" };
  const remote = mockRemote(requests, errors);
  registerWorkspaceExec(h.pi, () => remote);
  await assert.rejects(h.run({ action: "screenshot" }), /cannot display banner/);
  await assert.rejects(h.run({ action: "tabs" }), /cannot display banner/);
  assert.deepEqual(requests.map(r => r.action), ["status", "overlay", "status", "overlay"]);
  assert.equal((await h.run({ action: "status" })).details.session, "idle");
  errors.status = "No DISPLAY. Run in an authenticated X11 desktop session.";
  const tabs = await h.run({ action: "tabs" });
  assert.equal(tabs.details.indicator, false);
  await h.run({ action: "dom", tab: "page" });
  await assert.rejects(h.run({ action: "focus" }), /No DISPLAY/);
  delete errors.status;
  delete errors.overlay;
  await h.run({ action: "focus" });
  assert.deepEqual(requests.slice(-3).map(r => r.action), ["status", "overlay", "focus"]);
});

test("one remote input request follows the whole path, then double-clicks and types", async t => {
  const h = harness();
  t.after(h.shutdown);
  const requests: any[] = [];
  const remote = mockRemote(requests);
  registerWorkspaceExec(h.pi, () => remote);
  const result = await h.run({ action: "sequence", window: "123", mode: "instant", steps: [
    { action: "mousedown", x: "window.x + 50", y: "window.y + 30" },
    { action: "move", x: "cursor.x + 80", y: "cursor.y + 90", mode: "smooth" },
    { action: "move", x: "cursor.x + 300", y: "cursor.y" },
    { action: "mouseup" }, { action: "doubleclick" },
    { action: "key", key: "Ctrl+A", focusId: "entry" }, { action: "type", text: "Test text" },
  ] });
  assert.deepEqual(requests.map(r => r.action), ["status", "overlay", "windows", "sequence"]);
  const { steps, guard, lease } = requests.at(-1);
  assert.equal(lease, requests[1].lease);
  assert.equal(guard.id, "123");
  assert.equal(steps[0].motion, undefined);
  assert.equal(steps[0].x, -350);
  assert.deepEqual(steps[1].motion, travel({ x: -350, y: 130 }, { x: -270, y: 220 }));
  assert.equal(steps[2].motion, undefined);
  assert.deepEqual(steps.slice(3, 5).map((s: any) => s.action), ["mouseup", "click"]);
  assert.equal(steps[4].count, 2);
  assert.equal(steps[4].x, undefined);
  assert.equal(steps[5].chord.x11, "ctrl+a");
  assert.equal(steps[5].focusId, "entry");
  assert.equal(steps[6].text, "Test text");
  const data = JSON.parse(result.content[0].text);
  assert.equal(data.completed, 7);
  assert.deepEqual(data.cursor, { x: 30, y: 220 });
  assert.ok(!JSON.stringify(result).includes("Test text"));
});

test("sequence accepts window, screen and monitor expressions through the tool schema, drag endpoints and captureAfter", async t => {
  const h = harness();
  t.after(h.shutdown);
  const requests: any[] = [];
  const remote = mockRemote(requests);
  registerWorkspaceExec(h.pi, () => remote);
  const run = (args: Args) => h.run(validateToolArguments(h.tool, { name: "computer", id: "expressions", arguments: args }));
  const result = await run({ action: "sequence", monitor: "main", settleMs: 0, steps: [
    { action: "move", x: "screen.centerX", y: "monitor.height / 4" },
    { action: "drag", window: "123", monitor: "left", x: "window.left + 20", y: "window.top + 30",
      toX: "monitor.right - 25", toY: "cursor.y + window.height * .5" },
    { action: "click", x: "(window.x + window.right) / 2", y: "monitor.centerY - 300" },
    { action: "scroll", x: "cursor.x + 10", y: "window.centerY", delta: -1 },
  ], captureAfter: { x: "window.x + 12", y: "window.y + 10", width: "window.width / 2", height: "monitor.height / 6" } });
  const batch = requests.find(r => r.action === "sequence");
  assert.deepEqual(batch.guard, desktop.windows![0]);
  assert.deepEqual(batch.steps.map((s: any) => [s.action, s.x, s.y]), [
    ["move", 320, 270], ["mousedown", -380, 130], ["move", -25, 280], ["mouseup", undefined, undefined],
    ["click", 0, 240], ["scroll", 10, 250],
  ]);
  assert.ok(batch.steps.every((s: any) => !("window" in s) && !("monitor" in s) && !("toX" in s)));
  assert.deepEqual(JSON.parse(result.content[0].text).area, { x: -388, y: 110, width: 400, height: 180 });
  assert.deepEqual(requests.at(-1).guard, batch.guard);
  await run({ action: "sequence", window: "123", monitor: "left", settleMs: 0,
    steps: [{ action: "move", x: "window.centerX - 1", y: "screen.top + 450" }],
    captureAfter: { x: "monitor.x + 10", y: 100, width: 10, height: 10 } });
  assert.equal(requests.at(-1).x, -1270);
  assert.equal(requests.at(-1).guard, undefined, "a monitor-only crop must not acquire a window guard");
});

test("sequence rejects unresolved or conflicting expression contexts before the first input", async t => {
  const h = harness();
  t.after(h.shutdown);
  const requests: any[] = [];
  const remote = mockRemote(requests);
  registerWorkspaceExec(h.pi, () => remote);
  const move = { action: "move", x: "screen.centerX", y: "screen.centerY" } as const;
  const run = (steps: Args["steps"]) => h.run({ action: "sequence", steps });
  await assert.rejects(run([move, { ...move, x: "window.x + 5" }]), /Step 2: Invalid x\. Set window/);
  await assert.rejects(run([{ ...move, window: "123" }, { ...move, window: "456" }]), /Step 2: Use one window ID/);
  await assert.rejects(run([move, { ...move, monitor: "missing" }]), /Step 2: Unknown monitor/);
  await assert.rejects(run([move, { action: "drag", x: 1, y: 2, toX: "screen.width / 0", toY: 2 }]), /Step 2: Invalid x/);
  assert.ok(requests.every(r => ["status", "overlay", "windows"].includes(r.action)));
});

test("gesture modifiers stay on the press; paced multiline input stays one guarded command", async t => {
  const h = harness();
  t.after(h.shutdown);
  const requests: any[] = [];
  const remote = mockRemote(requests);
  registerWorkspaceExec(h.pi, () => remote);
  await h.run({ action: "sequence", steps: [
    { action: "drag", x: 40, y: 80, toX: 200, toY: 160, modifiers: ["shift"] },
    { action: "scroll", delta: 2, modifiers: ["ctrl"] }, { action: "click" },
    { action: "type", text: "ab\r\n😀", typeDelayMs: 20, focusId: "entry" },
  ] });
  const { steps } = requests.at(-1);
  assert.deepEqual(steps.map((s: any) => s.modifiers), [["shift"], undefined, undefined, ["ctrl"], undefined, undefined]);
  assert.deepEqual(steps.at(-1), { action: "type", text: "ab\n😀", typeDelayMs: 20, focusId: "entry" });
  await h.run({ action: "type", text: "line 1\nline 2", typeDelayMs: 25 });
  assert.equal(requests.at(-1).typeDelayMs, 25);
  await assert.rejects(h.run({ action: "move", modifiers: ["shift"], x: 1, y: 2 }), /modifiers/);
  await assert.rejects(h.run({ action: "key", key: "Enter", typeDelayMs: 1 }), /typeDelayMs/);
  await assert.rejects(h.run({ action: "sequence", steps: Array(3).fill({ action: "type", text: "12345678", typeDelayMs: 1000 }) }), /too long/);
  assert.equal(requests.filter(r => r.action === "sequence").length, 1);
});

test("standalone doubleclick takes one approach and emits the same pair as click count 2", async t => {
  const h = harness();
  t.after(h.shutdown);
  const requests: any[] = [];
  const remote = mockRemote(requests);
  registerWorkspaceExec(h.pi, () => remote);
  const point = { x: 360, y: 120 };
  const result = await h.run({ action: "doubleclick", ...point });
  const dbl = requests.at(-1);
  assert.equal(result.details.action, "doubleclick");
  assert.equal(dbl.action, "click");
  assert.equal(dbl.count, 2);
  assert.deepEqual(dbl.motion, travel(desktop.cursor, point, "quick"));
  remote.moveMouse(desktop.cursor!.x, desktop.cursor!.y);
  await h.run({ action: "click", ...point, count: 2 });
  assert.deepEqual(requests.at(-1), dbl);
  await h.run({ action: "move", x: 0, y: 0, mode: "instant" });
  assert.equal(requests.at(-1).motion, undefined);
});

test("invalid sequences are rejected before any input, even when the error is at the end", async t => {
  const h = harness();
  t.after(h.shutdown);
  const requests: any[] = [];
  const remote = mockRemote(requests);
  registerWorkspaceExec(h.pi, () => remote);
  const down = { action: "mousedown" } as const;
  const up = { action: "mouseup" } as const;
  const cases: [NonNullable<Args["steps"]>, RegExp][] = [
    [[], /1–128/], [[up], /Step 1: mouseup/], [[down], /matching mouseup/],
    [[down, down, up], /Step 2: Release/], [[down, { ...up, button: "right" }], /must match/],
    [[down, { action: "click" }, up], /Step 2: Release/],
    [[down, { action: "move", x: 1 }, up], /Step 2: Invalid y/],
    [[down, { action: "move", x: -10, y: 900 }, up], /Step 2: Point is outside/],
    [[down, up, { action: "wait", ms: 5001 }], /Step 3: wait/],
    [[down, up, { action: "key", key: "Ctrl" }], /Step 3: Use one key/],
    [[down, up, { action: "type", text: "a\tb" }], /Step 3: Use 1/],
    [[down, up, { action: "type", text: "a", typeDelayMs: 1001 }], /Step 3: typeDelayMs/],
    [[down, up, { action: "type", text: "abc".repeat(10), typeDelayMs: 1000 }], /Step 3: Typing too long/],
    [[down, up, { action: "click", modifiers: ["shift", "shift"] }], /Step 3: Use distinct/],
    [[down, { action: "move", modifiers: ["alt"], x: 2, y: 1 }, up], /Unexpected move field/],
    [[down, up, { action: "doubleclick", count: 2 }], /Step 3: Unexpected/],
    [Array(129).fill({ action: "wait", ms: 0 }), /1–128/],
    [Array(4).fill({ action: "wait", ms: 5000 }), /too long/],
  ];
  for (const [steps, message] of cases) await assert.rejects(h.run({ action: "sequence", steps }), message);
  assert.ok(requests.every(r => r.action === "status" || r.action === "overlay"));
});

test("one automatic session covers focus, typing, shortcuts and dragging without prompts", async t => {
  const h = harness();
  t.after(h.shutdown);
  const requests: any[] = [];
  const remote = mockRemote(requests);
  registerWorkspaceExec(h.pi, () => remote);
  const text = "中文 --file - + \u0024()";
  const type = { action: "type", text, window: "123" } as const;
  const f = JSON.parse((await h.run({ action: "focus" })).content[0].text);
  assert.equal(f.window.id, type.window);
  assert.equal(f.element.role, "Edit");
  await assert.rejects(h.run({ ...type, window: "456" }), /Focus changed/);
  await assert.rejects(h.run({ ...type, focusId: "stale" }), /Focus changed/);
  assert.deepEqual(requests.map(r => r.action), ["status", "overlay", "focus", "focus", "focus"]);
  const result = await h.run({ ...type, focusId: f.focusId });
  assert.equal(JSON.stringify(result).includes(text), false);
  assert.equal(requests.at(-1).text, text);
  assert.equal(requests.at(-1).remote, true);
  await h.run({ action: "key", key: "Ctrl+Shift+Tab" });
  assert.equal(requests.at(-1).chord.x11, "ctrl+shift+Tab");
  assert.deepEqual(requests.slice(-4).map(r => r.action), ["focus", "type", "focus", "key"]);
  await h.run({ action: "sequence", steps: [
    { action: "mousedown", x: 200, y: 80, button: "right" }, { action: "wait", ms: 500 },
    { action: "move", x: -800, y: 80 }, { action: "mouseup" },
  ] });
  assert.equal(requests.at(-1).steps.at(-1).button, "right");
  assert.equal(requests.filter(r => r.action === "overlay").length, 1);
  await h.command("stop");
  await assert.rejects(h.run(type), /stopped/);
  assert.equal(requests.at(-1).action, "closed");
});

test("noninteractive calls automatically start a session, explicit limits survive until resumed", async t => {
  const h = harness();
  t.after(h.shutdown);
  h.ctx.hasUI = false;
  const requests: any[] = [];
  const remote = mockRemote(requests);
  registerWorkspaceExec(h.pi, () => remote);
  const click = { action: "click", x: 100, y: 120 } as const;
  const shot = { action: "screenshot" } as const;
  await Promise.all([h.run(shot), h.run(click), h.run({ action: "key", key: "Enter" })]);
  assert.deepEqual(requests.map(r => r.action), ["status", "overlay", "status", "screenshot", "status", "click", "focus", "key"]);
  await h.command("view");
  await h.run(shot);
  await h.end();
  assert.equal((await h.run({ action: "status" })).details.readOnly, true);
  await assert.rejects(h.run(click), /view-only/);
  await assert.rejects(h.run({ ...click, action: "doubleclick" }), /view-only/);
  await assert.rejects(h.run({ action: "sequence", steps: [click] }), /view-only/);
  await assert.rejects(h.run({ action: "type", text: "blocked" }), /view-only/);
  await assert.rejects(h.run({ action: "uia", window: "123", operation: "invoke", element: "uia:0123456789abcdef01234567" }), /view-only/);
  await h.command("stop");
  assert.equal((await h.run({ action: "status" })).details.session, "stopped");
  await assert.rejects(h.run({ action: "start" }), /stopped/);
  await assert.rejects(h.run(shot), /stopped/);
  await assert.rejects(h.run(click), /stopped/);
  await h.command("start");
  await h.run(click);
  assert.equal(requests.filter(r => r.action === "click").length, 2);
  assert.equal(requests.filter(r => r.action === "overlay").length, 3);
});

test("live isolated X11: the registered tool can observe and move without UI or a setup command", {
  skip: process.env.PI_TEST_COMPUTER_X11 !== "1" || process.platform !== "linux", timeout: 15_000,
}, async t => {
  const h = harness();
  t.after(h.shutdown);
  h.ctx.hasUI = false;
  h.start();
  const area = { action: "screenshot", x: 20, y: 20, width: 30, height: 30 } as const;
  const visible = () => execFileSync("xwininfo", ["-root", "-tree"], { encoding: "utf8" }).includes("Pi Computer Use HUD");
  assert.equal(visible(), false);
  const shot = await h.run(area);
  assert.equal(visible(), true);
  assert.equal(shot.content[1].type, "image");
  const moved = await h.run({ action: "move", x: 190, y: 140 });
  assert.deepEqual(JSON.parse(moved.content[0].text).cursor, { x: 190, y: 140 });
  await h.run({ action: "stop" });
  assert.equal(visible(), false);
  await h.command("start");
  assert.equal(visible(), true);
  await h.end();
  assert.equal(visible(), false);
  await h.command("stop");
  await assert.rejects(h.run(area), /stopped/);
});

test("keyboard rejects missing focus, protected fields and unavailable input before any visual or input", async t => {
  const focused = { window: desktop.windows![0], focusId: "field", element: { password: true } };
  for (const [extra, message] of [
    [{}, /No keyboard focus/], [{ focused }, /protected field/],
    [{ focused, keyboard: false }, /Keyboard input unavailable/],
  ] as const) {
    const target = { label: "fake", remote: false, async invoke({ action }: { action: string }) {
      assert.equal(action, "focus");
      return Buffer.from(JSON.stringify({ ...desktop, ...extra }));
    } };
    await assert.rejects(perform(target, { action: "type", text: "test" }, t.signal, async () => {
      assert.fail("unexpected visual");
    }), message);
  }
});

async function settleProbe(requests: any[], start = 0) {
  const signal = AbortSignal.timeout(5000);
  while (!requests.slice(start).some(r => r.action === "status")) await delay(5, undefined, { signal });
  await delay(0);
}

test("automatic probe failures still warn and TUI folds screenshots without losing the model image", async t => {
  const h = harness();
  t.after(h.shutdown);
  const errors: Record<string, string> = { status: "no desktop" };
  const remote = mockRemote([], errors);
  registerWorkspaceExec(h.pi, () => remote);
  const warning = once(h.hooks, "notified", { signal: AbortSignal.timeout(5000) });
  h.start();
  await warning;
  assert.equal(h.notices[0], "Computer  devbox  Unavailable\nno desktop");
  delete errors.status;
  Object.assign(h.ctx, { mode: "tui" });
  const result = await h.run({ action: "screenshot", x: 12, y: 15, width: 80, height: 60 }, "shot");
  assert.equal(result.content.length, 1);
  assert.ok(result.details.screenshot);
  const msg = { ...result, role: "toolResult", toolName: "computer", toolCallId: "shot" };
  h.hooks.emit("context", { messages: [msg] });
  h.hooks.emit("context", { messages: [msg] });
  assert.equal(msg.content.length, 2);
  assert.equal(msg.content[1].data, result.details.screenshot);
  assert.equal(result.content.length, 1);
  const render = (expanded: boolean) => h.tool.renderResult(result, { expanded }, { fg: (_: string, s: string) => s },
    { keyHint: () => "ctrl+o", showImages: false }).render(100).join("\n");
  assert.match(render(false), /80×60.*ctrl\+o/);
  assert.doesNotMatch(render(false), /mapping/);
  assert.match(render(true), /mapping/);
  assert.ok(!render(true).includes(result.details.screenshot));
});

test("status shows two compact rows, keeps warnings and full details, and never inserts middle dots", async t => {
  const h = harness();
  t.after(h.shutdown);
  const remote = mockRemote([]);
  registerWorkspaceExec(h.pi, () => remote);
  const result = await h.run({ action: "status" });
  const render = (expanded = false, width = 100) => h.tool.renderResult(result, { expanded }, { fg: (_: string, s: string) => s },
    { keyHint: () => "ctrl+o", showImages: false }).render(width).map((s: string) => s.trimEnd());
  await h.command("status");
  assert.equal(render().join("\n").replace("  ctrl+o", ""), h.notices[0]);
  const data = { ...JSON.parse(result.content[0].text), windowsSessionId: 1,
    monitors: [{ width: 2560, height: 1440, primary: true }] };
  result.content[0].text = JSON.stringify(data);
  assert.deepEqual(render(), ["Computer  devbox  Session 1  Idle  ctrl+o", "2560×1440  Capture ✓  Mouse ✓  Keyboard ✓  UIA ✓"]);
  assert.equal(render(false, 28).length, 2);
  assert.match(render(true).join("\n"), /"windowsSessionId": 1/);
  result.content[0].text = JSON.stringify({ ...data, readOnly: true, session: "active", keyboard: false,
    focusAvailable: false, uia: false, notes: ["Missing\npermission"] });
  assert.deepEqual(render(), ["Computer  devbox  Session 1  Active  Read only  ctrl+o",
    "2560×1440  Capture ✓  Mouse ✓  Keyboard ✗  Focus ✗  UIA ✗", "Missing permission"]);
  result.content[0].text = JSON.stringify({ ...data, windowsSessionId: undefined, uia: false, session: "stopped" });
  assert.deepEqual(render(), ["Computer  devbox  Stopped  ctrl+o", "2560×1440  Capture ✓  Mouse ✓  Keyboard ✓"]);
  result.content[0].text = JSON.stringify({ completed: 3, area: { width: 64, height: 32 } });
  assert.deepEqual(render(), ["3 steps sent  64×32  ctrl+o"]);
});

test("automatic SSH checks surface degraded capabilities without opening a session", async t => {
  const h = harness();
  t.after(h.shutdown);
  let launches = 0;
  h.bus.on(SSH_EXEC_REQUEST, request => request.claim({
    kind: "remote", platform: "windows", shell: "pwsh", target: "devbox",
    async run(_command: string, opts: any) {
      launches++;
      opts.onStdout(Buffer.from(JSON.stringify({ ...desktop, windowsSessionId: 2, uia: false, notes: ["UI Automation unavailable"] })));
      return { exitCode: 0 };
    },
  }));
  const notified = once(h.hooks, "notified", { signal: AbortSignal.timeout(5000) });
  h.start();
  await notified;
  assert.equal(launches, 1);
  assert.match(h.notices[0], /devbox  Session 2  Idle\n.*UIA ✗\nUI Automation unavailable/);
});

test("SSH probes stay passive, switching cancels queued input and new targets start a fresh session", async t => {
  const h = harness();
  t.after(h.shutdown);
  const requests: any[] = [];
  let active: any = mockRemote(requests);
  registerWorkspaceExec(h.pi, () => active);
  h.start();
  await settleProbe(requests);
  assert.deepEqual(requests.map(r => r.action), ["status"]);
  assert.deepEqual(h.notices, []);
  await h.command("status");
  assert.equal(h.notices[0], "Computer  devbox  Idle\n1920×1080  2 displays  Capture ✓  Mouse ✓  Keyboard ✓  UIA ✓");
  const click = { action: "click", window: "123", x: "window.x + 20", y: "window.centerY" } as const;
  const result = await h.run({ action: "screenshot", window: "123" });
  assert.equal(result.content[1].type, "image");
  assert.equal(JSON.parse(result.content[0].text).area.x, -400);
  await h.run(click);
  assert.equal(requests.at(-1).x, -380);
  assert.equal(requests.at(-1).y, 250);
  assert.equal(requests.at(-1).guard.id, "123");
  const old = resolveTarget(h.pi, h.ctx.cwd);
  const queued = h.run(click);
  h.bus.emit("ssh-remote:environment", { action: "connect", status: "started" });
  await assert.rejects(queued, /changed/);
  active = { kind: "connecting" };
  assert.throws(() => resolveTarget(h.pi, h.ctx.cwd), /connecting/);
  active = { kind: "failed", error: "disconnected" };
  await assert.rejects(h.run({ action: "status" }), /disconnected/);
  active = mockRemote(requests);
  const before = requests.length;
  h.bus.emit("ssh-remote:environment", { action: "connect", status: "succeeded" });
  await settleProbe(requests, before);
  assert.equal(h.notices.length, 1);
  assert.equal(requests.at(-1).action, "status");
  await assert.rejects(old.invoke({ action: "status" }, t.signal), /connection changed/);
  await h.run(click);
  assert.equal(requests.filter(req => req.action === "overlay").length, 2);
  await h.command("view");
  h.bus.emit("ssh-remote:environment", { action: "connect", status: "started" });
  await assert.rejects(h.run(click), /view-only/);
  await h.command("stop");
  h.bus.emit("ssh-remote:environment", { action: "exit" });
  await assert.rejects(h.run(click), /stopped/);
  assert.equal(requests.filter(req => req.action === "click").length, 2);
});

test("SSH transport loss ends the session, cancels queued input and still allows tool stop", async t => {
  const h = harness();
  t.after(h.shutdown);
  h.start();
  const requests: any[] = [];
  let active: ReturnType<typeof mockRemote> | { kind: "failed"; error: string } = mockRemote(requests);
  registerWorkspaceExec(h.pi, () => active);
  await h.run({ action: "start" });
  const queued = h.run({ action: "key", key: "Enter" });
  active = { kind: "failed", error: "connection lost" };
  h.bus.emit("ssh-remote:environment", { action: "disconnect", status: "failed", source: "transport" });
  await assert.rejects(queued, /changed/);
  await assert.rejects(h.run({ action: "start" }), /connection lost/);
  const stop = await h.run({ action: "stop" });
  assert.equal(stop.details.session, "idle");
  assert.deepEqual(requests.map(r => r.action), ["status", "overlay", "killed"]);
});

test("an open session cannot transfer its access to a replacement SSH client before notification", async t => {
  const h = harness();
  t.after(h.shutdown);
  h.start();
  const first: any[] = [];
  const second: any[] = [];
  let remote = mockRemote(first);
  registerWorkspaceExec(h.pi, () => remote);
  await h.run({ action: "start" });
  remote = mockRemote(second);
  await assert.rejects(h.run({ action: "key", key: "Enter" }), /connection changed/);
  assert.deepEqual(second, []);
  h.bus.emit("ssh-remote:environment", { action: "connect", status: "succeeded" });
  await settleProbe(second);
  await h.run({ action: "focus" });
  assert.deepEqual(second.map(r => r.action), ["status", "status", "overlay", "focus"]);
});

test("an incompatible remote or duplicate provider never falls back to local input", t => {
  const h = harness();
  t.after(h.shutdown);
  h.bus.on("@99percentpeople/pi-workspace-files/request-v1", req => req.claim("legacy", {}));
  assert.throws(() => resolveTarget(h.pi, h.ctx.cwd), /Update SSH Remote.*exec-v1.*Local desktop access is blocked/);
  h.bus.on(SSH_EXEC_REQUEST, req => { req.claim({}); req.claim({}); });
  assert.throws(() => resolveTarget(h.pi, h.ctx.cwd), /Multiple/);
});

test("only recent computer images are forwarded, original files and other tool images remain", async t => {
  const h = harness();
  t.after(h.shutdown);
  const active = mockRemote([]);
  registerWorkspaceExec(h.pi, () => active);
  const messages = [];
  for (const id of ["a", "b", "c"]) {
    const { content } = await h.run({ action: "screenshot" }, id);
    messages.push({ role: "toolResult", toolName: "computer", toolCallId: id, content });
  }
  await h.run({ action: "stop" });
  messages.push({ ...messages[0], toolName: "read" });
  h.hooks.emit("context", { messages });
  assert.deepEqual(messages.map(m => m.content.length), [1, 2, 2, 2]);
});

test("headless or Wayland desktop detection fails with an actionable reason", {
  skip: process.platform !== "linux" || !!process.env.DISPLAY,
}, async t => {
  await assert.rejects(perform(createTarget(), { action: "status" }, t.signal), /DISPLAY|Wayland|python3/);
});

test("screenshots are routed to the remote workspace, with overwrite checks", async t => {
  const h = harness();
  t.after(h.shutdown);
  const active = mockRemote([]);
  registerWorkspaceExec(h.pi, () => active);
  const output = new Map<string, Buffer>();
  h.bus.on("@99percentpeople/pi-workspace-files/request-v1", req => req.claim("test-remote", {
    resolvePath: (path: string) => "/srv/project/" + path,
    dirname: () => "/srv/project/artifacts",
    exists: async (path: string) => output.has(path),
    mkdir: async () => {},
    writeFile: async (path: string, data: Buffer) => output.set(path, data),
  }));
  const args = { action: "screenshot", path: "artifacts/example.png" } as const;
  const result = await h.run(args);
  assert.equal(output.get("/srv/project/artifacts/example.png")?.toString("base64"), result.content[1].data);
  await assert.rejects(h.run(args), /already exists/);
  await assert.rejects(h.run({ ...args, path: "a.jpg" }), /PNG/);
});

test("captureAfter validates before input, re-samples cursor, saves PNG and never replays a failed capture", async t => {
  const h = harness();
  t.after(h.shutdown);
  const requests: any[] = [];
  const errors: Record<string, string> = {};
  const active = mockRemote(requests, errors);
  registerWorkspaceExec(h.pi, () => active);
  const output = new Map<string, Buffer>();
  h.bus.on("@99percentpeople/pi-workspace-files/request-v1", req => req.claim("test-remote", {
    resolvePath: (path: string) => path, dirname: () => "/srv/project", mkdir: async () => {},
    exists: async (path: string) => output.has(path), writeFile: async (path: string, png: Buffer) => output.set(path, png),
  }));
  const args = { action: "click", x: 124, y: 310, holdMs: 40, settleMs: 0,
    captureAfter: { x: "cursor.x - 10", y: "cursor.y", width: 60, height: 20 } } as const;
  const clicks = () => requests.filter(r => r.action === "click");
  await assert.rejects(h.run({ ...args, captureAfter: { x: 99 } }), /Invalid y/);
  assert.equal(clicks().length, 0);
  const result = await h.run({ ...args, path: "frame.png" });
  assert.equal(result.content[1].data, output.get("frame.png")?.toString("base64"));
  assert.deepEqual(JSON.parse(result.content[0].text).area, { x: 114, y: 310, width: 60, height: 20 });
  assert.equal(clicks()[0].holdMs, 40);
  await assert.rejects(h.run({ ...args, path: "frame.png" }), /already exists/);
  assert.equal(clicks().length, 1);
  const typed = await h.run({ action: "type", text: "sample", window: "123", captureAfter: true, settleMs: 0 });
  assert.equal(JSON.parse(typed.content[0].text).sent, true);
  assert.equal(JSON.parse(typed.content[0].text).area.width, 800);
  errors.screenshot = "capture unavailable";
  await assert.rejects(h.run(args), /Action completed but capture failed/);
  assert.equal(clicks().length, 2);
});

function pixelFixture() {
  const area = { x: -110, y: 10, width: 8, height: 6 };
  const makePng = (delta = 0, deflateLevel = 9) => {
    const image = new PNG({ width: area.width, height: area.height });
    image.data.fill(255);
    image.data[(1 * area.width + 2) * 4] -= delta;
    image.data[(3 * area.width + 4) * 4 + 2] -= delta;
    return PNG.sync.write(image, { deflateLevel: deflateLevel as 0 | 9 });
  };
  const inputs: string[] = [];
  const replies: Buffer[] = [];
  const target = { label: "test", remote: false, async invoke(request: any) {
    if (request.action === "status") return Buffer.from(JSON.stringify(desktop));
    if (request.action === "screenshot") return replies.shift() ?? makePng();
    inputs.push(request.action);
    return Buffer.from(JSON.stringify({ cursor: { x: 20, y: 40 }, completed: request.steps?.length }));
  } };
  return { target, area, inputs, replies, makePng };
}

test("verifyChange compares RGB not compressed bytes, reports global bounds and never replays input", async t => {
  const { target, area, inputs, replies, makePng } = pixelFixture();
  const args: Args = { action: "sequence", steps: [{ action: "drag", x: 5, y: 6, toX: 20, toY: 40 }],
    verifyChange: true, diffOnly: true, captureAfter: area, settleMs: 0 };
  const invoke = (overrides: Partial<Args> = {}) => perform(target, { ...args, ...overrides }, t.signal);
  replies.push(makePng(), makePng(0, 0));
  const same = await invoke();
  assert.equal((same.data as any).changed, false);
  assert.equal((same.data as any).imageOmitted, true);
  assert.equal(same.png, undefined);
  assert.deepEqual(inputs, ["sequence"]);
  replies.push(makePng(), makePng(8));
  const diff = await invoke({ tolerance: 7, minChangedPixels: 2 });
  const info = diff.data as any;
  assert.equal(info.changed, true);
  assert.equal(info.changedPixels, 2);
  assert.equal(info.completed, 1);
  assert.deepEqual(info.comparedArea, area);
  assert.deepEqual(info.area, { x: -108, y: 11, width: 3, height: 3 });
  assert.deepEqual(info.changeBounds, info.area);
  const crop = PNG.sync.read(diff.png!);
  assert.equal(crop.data[0], 247);
  assert.equal(crop.data[34], 247);
  replies.push(makePng(), makePng(8));
  const ignored = await invoke({ tolerance: 8 });
  assert.equal((ignored.data as any).changedPixels, 0);
  replies.push(makePng(), makePng(8));
  const threshold = await invoke({ minChangedPixels: 3, diffOnly: false });
  assert.equal((threshold.data as any).changed, false);
  assert.equal((threshold.data as any).changedPixels, 2);
  assert.deepEqual((threshold.data as any).area, area);
  await assert.rejects(invoke({ minChangedPixels: 49 }), /minChangedPixels/);
  await assert.rejects(invoke({ tolerance: 255 }), /tolerance/);
  await assert.rejects(invoke({ captureAfter: false }), /captureAfter/);
  await assert.rejects(invoke({ path: "output.png" }), /diffOnly/);
  replies.push(Buffer.from("bad PNG"));
  await assert.rejects(invoke(), /Capture dimensions/);
  assert.equal(inputs.length, 4);
  replies.push(makePng(), Buffer.from("bad PNG"));
  await assert.rejects(invoke(), /Action completed but capture failed/);
  assert.equal(inputs.length, 5);
});

test("batch checks validate all rectangles before input and reject isolated endpoint changes", async t => {
  const { target, area, inputs, replies, makePng } = pixelFixture();
  const steps = Array(128).fill({ action: "wait", ms: 0 });
  const args: Args = { action: "sequence", steps, captureAfter: area, verifyChange: true, settleMs: 0 };
  const run = async (extra: Partial<Args>) => (await perform(target, { ...args, ...extra }, t.signal)).data as any;
  const first = { x: area.x + 2, y: area.y + 1, width: 1, height: 1 };
  const second = { x: area.x + 4, y: area.y + 3, width: 1, height: 1 };
  await assert.rejects(run({ verifyRegions: [{ ...area, x: area.x - 1 }] }), /inside captureAfter/);
  await assert.rejects(run({ verifyRegions: [{ ...first, minChangedHeight: 2 }] }), /minChangedHeight/);
  await assert.rejects(run({ verifyRegions: Array(17).fill(first) }), /1–16/);
  assert.equal(inputs.length, 0);
  replies.push(makePng(), makePng(9), makePng(), makePng(9), makePng(), makePng(9));
  const ok = await run({ minChangedWidth: 3, minChangedHeight: 3, verifyRegions: [first, second] });
  assert.equal(ok.completed, 128);
  assert.equal(ok.changed, true);
  assert.deepEqual(ok.regions.map((r: any) => r.changeBounds), [first, second]);
  const miss = await run({ verifyRegions: [first, { ...second, x: area.x }] });
  assert.equal(miss.changed, false);
  assert.equal(miss.regions[1].changedPixels, 0);
  assert.equal((await run({ minChangedWidth: 4 })).changed, false);
  assert.equal(inputs.length, 3);
  assert.equal(replies.length, 0);
});

test("visual waits use a fixed baseline, reset quiet time on change and return only the last sample", async t => {
  const { target, area, inputs, replies, makePng } = pixelFixture();
  const args = { action: "waitUntil", condition: "changed", intervalMs: 50, timeoutMs: 1500, captureAfter: area } as const;
  replies.push(makePng(), makePng(2), makePng(4));
  const changed = await perform(target, { ...args, tolerance: 2 }, t.signal);
  assert.equal((changed.data as any).matched, true);
  assert.equal((changed.data as any).samples, 3);
  assert.deepEqual(changed.png, makePng(4));
  replies.push(makePng(100), makePng(), makePng());
  const stable = await perform(target, { ...args, condition: "stable", stableMs: 50 }, t.signal);
  assert.equal((stable.data as any).matched, true);
  assert.ok((stable.data as any).samples >= 3);
  const timeout = await perform(target, { ...args, timeoutMs: 100 }, t.signal);
  assert.equal((timeout.data as any).timedOut, true);
  assert.equal((timeout.data as any).matched, false);
  assert.deepEqual(timeout.png, makePng());
  assert.deepEqual(inputs, []);
  await assert.rejects(perform(target, { ...args, captureAfter: false }, t.signal), /captureAfter/);
  await assert.rejects(perform(target, { ...args, intervalMs: 0 }, t.signal), /intervalMs/);
  await assert.rejects(perform(target, { ...args, timeoutMs: 30001 }, t.signal), /timeoutMs/);
});

test("window and focus waits are read-only, bounded and abortable, and reject unrelated fields", async t => {
  const h = harness();
  t.after(h.shutdown);
  const requests: any[] = [];
  const active = mockRemote(requests);
  registerWorkspaceExec(h.pi, () => active);
  await h.command("view");
  const wait = async (args: object) => JSON.parse((await h.run({ action: "waitUntil", ...args })).content[0].text);
  assert.equal((await wait({ condition: "window", title: "DiTo" })).window.id, "123");
  assert.equal((await wait({ condition: "windowGone", window: "456" })).matched, true);
  assert.equal((await wait({ condition: "focusChanged", focusId: "old" })).focusId, "fake-1");
  assert.equal((await wait({ condition: "window", title: "missing", timeoutMs: 80 })).timedOut, true);
  await assert.rejects(wait({ condition: "windowGone" }), /window ID/);
  await assert.rejects(wait({ condition: "focusChanged" }), /previous focusId/);
  await assert.rejects(wait({ condition: "window", title: "Editor", text: "never" }), /Unexpected/);
  assert.ok(requests.every(r => ["status", "overlay", "windows", "focus"].includes(r.action)));
  const abort = new AbortController();
  const target = { label: "test", remote: false, async invoke() { return Buffer.from(JSON.stringify(desktop)); } };
  const pending = perform(target, { action: "waitUntil", condition: "window", title: "not here" }, abort.signal);
  abort.abort(new Error("operator stopped"));
  await assert.rejects(pending, /operator stopped/);
});

test("Windows UIA dispatch guards the element and window, validates selectors and never falls back to a click", async t => {
  const requests: any[] = [];
  const element = "uia:0123456789abcdef01234567";
  const control = { name: "Preview", role: "ControlType.CheckBox", toggle: "On" } as const;
  let capable = true, stale = false;
  const target = { label: "test", remote: true, windowsEvents: true, async invoke(req: any) {
    requests.push(req);
    const json = (data: unknown) => Buffer.from(JSON.stringify(data));
    if (req.action === "windows") return json({ ...desktop, mouse: false, uia: true, uiaActions: capable, nativeEvents: true });
    if (req.action === "inspect") return json({ elements: [{ element, operations: ["toggle"] }] });
    if (stale) throw new Error("Stale UIA element");
    const state = { source: "uia", condition: req.eventWait.condition, window: desktop.windows![0], matched: true,
      timedOut: false, waitedMs: 20, samples: 2, signals: 1, control: req.eventWait.condition === "controlGone" ? null : { ...control, ...req.eventWait.control } };
    return json(req.action === "waitUntil" ? state : { sent: true, waitFor: state });
  } };
  const run = async (args: Args) => (await perform(target, args, t.signal, undefined, { lease: "lease" })).data as any;
  const action = { action: "uia", window: "123", operation: "toggle", element, waitFor: { event: "controlState", control } } as const;
  const wait = { action: "waitUntil", window: "123", condition: "controlGone", control: { automationId: "panel" } } as const;
  await assert.rejects(run({ ...action, window: undefined }), /window ID/);
  await assert.rejects(run({ ...action, element: "button" }), /inspect/);
  await assert.rejects(run({ ...action, x: 1 }), /Unexpected/);
  await assert.rejects(run({ ...action, waitFor: { event: "controlState", control: { name: "Preview" } } }), /controlState/);
  await assert.rejects(run({ ...wait, control }), /controlState/);
  await assert.rejects(run({ ...wait, control: { role: "ControlType.Button" } }), /name or automationId/);
  await assert.rejects(perform({ ...target, windowsEvents: false }, wait, t.signal), /require Windows/);
  assert.equal(requests.length, 0);
  assert.equal((await run({ action: "inspect", window: "123" })).elements[0].element, element);
  const result = await run(action);
  assert.equal(result.waitFor.control.toggle, "On");
  assert.equal(requests.at(-1).guard.id, "123");
  assert.equal(requests.at(-1).lease, "lease");
  assert.equal(requests.at(-1).eventWait.window, "123");
  assert.equal(requests.at(-1).element, element);
  assert.equal((await run(wait)).control, null);
  assert.equal((await run({ ...wait, condition: "controlState", control: { name: "Preview", selected: false } })).source, "uia");
  assert.equal(requests.at(-1).eventWait.control.selected, false);
  capable = false;
  await assert.rejects(run(action), /unavailable/);
  capable = stale = true;
  await assert.rejects(run(action), /Stale/);
  assert.deepEqual(requests.filter(r => !["inspect", "windows", "waitUntil"].includes(r.action)).map(r => r.action), ["uia", "uia"]);
});

test("Windows event waits validate before input, share dispatch, preserve focus and never replay on timeout or missing results", async t => {
  const calls: any[] = [];
  const focused = { window: desktop.windows![0], focusId: "field-1" };
  let supported = true, missing = false;
  const target = {
    label: "devbox", remote: true, windowsEvents: true,
    async invoke(request: any) {
      calls.push(request);
      const json = (data: unknown) => Buffer.from(JSON.stringify(data));
      if (!request.eventWait) return json({ ...desktop, focused, nativeEvents: supported });
      const { condition } = request.eventWait;
      const matched = request.action !== "sequence";
      const event = { source: "winEvent", matched, timedOut: !matched, waitedMs: 60, samples: 2, signals: 1,
        condition, window: matched ? focused.window : null, focusId: "field-2" };
      if (request.action === "waitUntil") return json(event);
      return json({ completed: request.steps?.length, cursor: { x: 10, y: 20 }, sent: true, waitFor: missing ? undefined : event });
    },
  };
  const run = async (args: Args) => (await perform(target, args, t.signal, undefined, { lease: "lease" })).data as any;
  const key = { action: "key", focusId: "field-1", key: "Tab", waitFor: { event: "focusChanged" } } as const;
  await assert.rejects(perform({ ...target, windowsEvents: false }, key, t.signal), /requires Windows/);
  await assert.rejects(run({ ...key, waitFor: { event: "windowClosed" } }), /window ID or title/);
  await assert.rejects(run({ ...key, waitFor: { ...key.waitFor, title: "Editor" } }), /Unexpected/);
  await assert.rejects(run({ ...key, waitFor: { ...key.waitFor, timeoutMs: 30001 } }), /timeoutMs/);
  await assert.rejects(run({ action: "wait", ms: 1, waitFor: key.waitFor }), /requires input/);
  assert.equal(calls.length, 0);
  const state = await run({ action: "waitUntil", condition: "window", title: "Editor", intervalMs: 2000, timeoutMs: 30000 });
  assert.equal(state.matched, true);
  assert.equal(calls[0].eventWait.intervalMs, 2000);
  assert.equal(calls[0].lease, "lease");
  const focus = await run(key);
  assert.equal(focus.focusId, "field-1");
  assert.equal(focus.waitFor.focusId, "field-2");
  const result = await run({ action: "sequence", window: "123", steps: [{ action: "click", x: 50, y: 150 }],
    waitFor: { event: "windowOpened", title: "New", timeoutMs: 60 } });
  assert.equal(result.completed, 1);
  assert.equal(result.waitFor.timedOut, true);
  assert.equal(calls.at(-1).eventWait.condition, "window");
  assert.equal(calls.at(-1).eventWait.window, undefined);
  assert.equal(calls.at(-1).guard.id, "123");
  assert.deepEqual(calls.map(c => c.action), ["waitUntil", "focus", "key", "windows", "sequence"]);
  supported = false;
  await assert.rejects(run(key), /no input sent/);
  missing = supported = true;
  await assert.rejects(run(key), /Observe before retrying/);
  assert.equal(calls.filter(c => c.action === "key").length, 2);
});

test("straight drags preserve step numbers, preflight the endpoint and count the full timing budget", async t => {
  const h = harness();
  t.after(h.shutdown);
  const requests: any[] = [];
  const errors: Record<string, string> = {};
  const active = mockRemote(requests, errors);
  registerWorkspaceExec(h.pi, () => active);
  const stroke = { action: "drag", x: 20, y: 70, toX: "cursor.x + 80", toY: "cursor.y", button: "right", durationMs: 160 };
  const args = { action: "sequence", mode: "instant", steps: [stroke, { action: "wait", ms: 10 }, stroke] };
  const invalid = (last: object) => h.run({ ...args, steps: [stroke, last] });
  await assert.rejects(invalid({ ...stroke, toY: undefined }), /Step 2: drag needs/);
  await assert.rejects(invalid({ ...stroke, toX: 9000 }), /Step 2: Point/);
  await assert.rejects(invalid({ ...stroke, holdMs: 1 }), /Step 2: Unexpected/);
  await assert.rejects(h.run({ ...args, steps: [{ action: "mousedown" }, stroke] }), /Step 2: Release/);
  await assert.rejects(h.run({ ...args, steps: Array(4).fill({ ...stroke, durationMs: 5000 }) }), /too long/);
  assert.equal(requests.filter(r => r.action === "sequence").length, 0);
  const result = await h.run(args);
  assert.equal(JSON.parse(result.content[0].text).completed, 3);
  const steps = requests.find(r => r.action === "sequence").steps;
  assert.deepEqual(steps.map((s: any) => s.action), ["mousedown", "move", "mouseup", "wait", "mousedown", "move", "mouseup"]);
  assert.equal(steps[0].motion, undefined);
  assert.equal(steps[1].x, 100);
  assert.equal(steps[1].durationMs, 160);
  assert.equal(steps[2].button, "right");
  errors.sequence = "Step 6: Target window is covered";
  await assert.rejects(h.run(args), /Step 3: Target window is covered/);
});

test("Windows one-shot helpers pin the session across probes, HUD and input; a switch requires explicit resume", async t => {
  const h = harness();
  t.after(h.shutdown);
  const requests: any[] = [];
  let sessionId = 7;
  let lost!: () => void;
  let closed = Promise.withResolvers<void>();
  const remote = { ...mockRemote([]), workspace: { platform: "windows" as const, shell: "pwsh" as const, cwd: "C:\\project", home: "C:\\project" } };
  remote.client.run = async (_command, opts) => {
    const source = opts.input.toString();
    const r = JSON.parse(Buffer.from(source.match(/FromBase64String\('([^']+)'\)/)[1], "base64").toString());
    requests.push(r);
    if (r.action === "dismiss") closed.resolve();
    else {
      assert.match(source, /public static class SessionGuard/);
      if (r.action === "overlay") {
        closed = Promise.withResolvers<void>();
        lost = () => { opts.onStdout(Buffer.from("PI-HUD-DESKTOP-LOST\n")); closed.resolve(); };
        opts.onStdout(Buffer.from("PI-HUD-READY\n"));
        await closed.promise;
      } else if (r.action === "status") {
        opts.onStdout(Buffer.from(JSON.stringify({ ...desktop, windowsSessionId: sessionId })));
      } else assert.fail("unexpected dispatch " + r.action);
    }
    return { exitCode: 0, stdout: Buffer.alloc(0), stderr: Buffer.alloc(0) };
  };
  registerWorkspaceExec(h.pi, () => remote);
  await h.run({ action: "start" });
  sessionId++;
  await assert.rejects(h.run({ action: "click", x: 5, y: 8 }), /changed Windows session/);
  assert.deepEqual(requests.map(r => [r.action, r.windowsSessionId]), [["status", undefined], ["overlay", 7], ["status", 7], ["dismiss", 7]]);
  await assert.rejects(h.run({ action: "start" }), /stopped/);
  assert.equal((await h.run({ action: "status" })).details.session, "stopped");
  await h.command("start");
  assert.equal(requests.at(-1).windowsSessionId, 8);
  lost();
  await assert.rejects(h.run({ action: "screenshot" }), /stopped/);
  assert.equal(requests.at(-1).action, "overlay");
});

test("negotiated Windows region capture shares the input RPC and guard errors preserve the worker", async t => {
  let launches = 0;
  const requests: any[] = [];
  let invalid = false;
  const target = createTarget({ kind: "remote", target: "devbox", platform: "windows", shell: "pwsh", duplex: true,
    async run(_command, opts) {
      launches++;
      const ended = Promise.withResolvers<void>();
      const reply = (body: Buffer) => {
        opts.onStdout!(Buffer.from(`PI1 ${body.length}\n`));
        opts.onStdout!(body.subarray(0, 5));
        opts.onStdout!(body.subarray(5));
      };
      opts.onStdin!(line => {
        if (!line) return ended.resolve();
        const request = JSON.parse(Buffer.from(line.toString(), "base64").toString());
        requests.push(request);
        if (request.action === "status") return reply(Buffer.from(JSON.stringify({ ...desktop, nativeEvents: true, windowsSessionId: 4 })));
        if (request.action === "click") return reply(Buffer.from("!Target window is covered"));
        const waitFor = { condition: request.eventWait.condition, source: "winEvent", matched: true, timedOut: false,
          samples: 1, signals: 0, waitedMs: 0, window: desktop.windows![0] };
        const meta = Buffer.from(JSON.stringify({ completed: 3, cursor: { x: 15, y: 30 }, waitFor }) + "\n");
        const png = Buffer.alloc(24);
        Buffer.from("89504e470d0a1a0a", "hex").copy(png);
        png.writeUInt32BE(invalid ? 99 : 10, 16);
        png.writeUInt32BE(20, 20);
        reply(Buffer.concat([meta, png]));
      });
      reply(Buffer.from("region-v1"));
      await ended.promise;
      return { stdout: Buffer.alloc(0), stderr: Buffer.alloc(0), exitCode: 0 };
    },
  }, true);
  t.after(() => target.close?.());
  const area = { x: 1, y: 3, width: 10, height: 20 };
  const args: Args = { action: "sequence", steps: [{ action: "drag", x: 1, y: 3, toX: 15, toY: 30 }],
    waitFor: { event: "foregroundChanged" }, captureAfter: area, settleMs: 85 };
  await assert.rejects(perform(target, { action: "click", x: 1, y: 3 }, t.signal), /covered/);
  const result = await perform(target, args, t.signal);
  assert.equal(launches, 1);
  assert.deepEqual(requests.map(r => r.action), ["status", "click", "status", "sequence"]);
  assert.deepEqual(requests.map(r => r.windowsSessionId), [undefined, 4, 4, 4]);
  assert.equal(requests[3].afterRegion.settleMs, 85);
  assert.equal((result.data as any).waitFor.event, "foregroundChanged");
  assert.deepEqual((result.data as any).area, area);
  assert.equal((result.data as any).completed, 1);
  assert.equal(result.png?.length, 24);
  invalid = true;
  await assert.rejects(perform(target, args, t.signal), /Input was dispatched/);
  assert.equal(requests.length, 6);
});

test("motion defaults, per-step overrides, timing bounds and abortable observation waits", async t => {
  const h = harness();
  t.after(h.shutdown);
  const requests: any[] = [];
  const active = mockRemote(requests);
  registerWorkspaceExec(h.pi, () => active);
  const args = { action: "sequence", durationMs: 120, moveSteps: 4, easing: "linear", captureAfter: true, settleMs: 0,
    steps: [{ action: "mousedown", x: 100, y: 100, mode: "instant" }, { action: "move", x: 150, y: 150 },
      { action: "move", x: 170, y: 160, durationMs: 25, moveSteps: 1 }, { action: "mouseup" }] } as const;
  const out = await h.run(args);
  assert.equal(JSON.parse(out.content[0].text).completed, 4);
  const { steps } = requests.find(r => r.action === "sequence");
  assert.equal(steps[0].motion, undefined);
  assert.deepEqual(steps[1].motion, [0.25, 0.5, 0.75]);
  assert.equal(steps[1].durationMs, 120);
  assert.equal(steps[2].durationMs, 25);
  assert.deepEqual(steps[2].motion, []);
  for (const invalid of [{ mode: "instant" }, { durationMs: 5001 }, { moveSteps: 0 }, { settleMs: -1 }]) {
    await assert.rejects(h.run({ ...args, ...invalid }), /timing|durationMs|moveSteps|settleMs/);
  }
  const long = { action: "doubleclick", x: 100, y: 100, holdMs: 5000 };
  await assert.rejects(h.run({ action: "sequence", steps: [long, long] }), /too long/);
  assert.equal(requests.filter(r => r.action === "sequence").length, 1);
  await h.command("view");
  const wait = await h.run({ action: "wait", ms: 5, captureAfter: true });
  assert.equal(wait.content[1].type, "image");
  await assert.rejects(h.run({ action: "wait", ms: 5001 }), /wait needs/);
  const stop = new AbortController();
  const pending = perform(createTarget(), { action: "wait", ms: 5000 }, stop.signal);
  stop.abort();
  await assert.rejects(pending, /aborted/);
});

test("duplex helper frames survive fragmentation, reject a changed connection and never replay lost input", async t => {
  for (const platform of ["Linux", "Darwin", "Windows"]) {
    const h = harness();
    t.after(h.shutdown);
    let launches = 0, writes = 0, closes = 0;
    const client = {
      transport: "rsh" as const,
      async runChecked() { throw new Error("unexpected"); },
      async run(command: string, opts: any) {
        if (command === "uname -s") opts.onStdout(Buffer.from(platform));
        else {
          launches++;
          const eof = Promise.withResolvers<void>();
          const frame = (data: Buffer) => {
            const bytes = Buffer.concat([Buffer.from(`PI1 ${data.length}\n`), data]);
            for (let i = 0; i < bytes.length; i += 3) opts.onStdout(bytes.subarray(i, i + 3));
          };
          const source = Buffer.from(opts.input.toString(), "base64").toString();
          assert.ok(source.includes("PI1 "));
          opts.onStdin((line?: Buffer) => {
            if (!line) return eof.resolve();
            writes++;
            const req = JSON.parse(Buffer.from(line.toString(), "base64").toString());
            if (req.action === "click") { eof.resolve(); return; }
            frame(Buffer.from(JSON.stringify(platform === "Windows" ? { ...desktop, windowsSessionId: 7 } : desktop)));
          });
          frame(Buffer.alloc(0));
          await eof.promise;
          closes++;
        }
        return { exitCode: 0, stdout: Buffer.alloc(0), stderr: Buffer.alloc(0) };
      },
    };
    const state = { ...mockRemote([]), client, workspace: platform === "Windows"
      ? { platform: "windows" as const, shell: "pwsh" as const, cwd: "C:\\project", home: "C:\\project" }
      : mockRemote([]).workspace };
    let current = state;
    registerWorkspaceExec(h.pi, () => current);
    const target = resolveTarget(h.pi, h.ctx.cwd, true);
    t.after(() => target.close?.());
    await perform(target, { action: "status" }, t.signal);
    await assert.rejects(perform(target, { action: "click", x: 55, y: 55 }, t.signal), /exited/);
    assert.equal(launches, 1);
    assert.equal(writes, 3);
    await perform(target, { action: "status" }, t.signal);
    current = { ...state, client: { ...client } };
    await assert.rejects(perform(target, { action: "status" }, t.signal), /connection changed/);
    await target.close?.();
    assert.equal(writes, 4);
    assert.equal(closes, 2);
  }
});

test("worker fallback is limited to startup and a corrupt or cancelled reply cannot replay input", async t => {
  for (const failure of ["startup", "oversize", "cancel"]) {
    let attempts = 0, dispatched = 0, legacy = 0;
    const stop = new AbortController();
    const target = createTarget({ kind: "remote", target: "devbox", platform: "windows", shell: "pwsh", duplex: true,
      async run(_command, opts) {
        if (!opts.onStdin) {
          legacy++;
          opts.onStdout!(Buffer.from(JSON.stringify({ ...desktop, windowsSessionId: 12 })));
        } else {
          attempts++;
          if (failure === "startup") throw new Error("No duplex support");
          const ended = Promise.withResolvers<void>();
          opts.onStdin(data => {
            if (!data) return ended.resolve();
            dispatched++;
            if (failure === "cancel") stop.abort();
            else opts.onStdout!(Buffer.from("PI1 33554433\n"));
          });
          opts.onStdout!(Buffer.from("PI1 0\n"));
          await ended.promise;
        }
        return { stdout: Buffer.alloc(0), stderr: Buffer.alloc(0), exitCode: 0 };
      },
    }, true);
    t.after(() => target.close?.());
    if (failure === "startup") {
      await perform(target, { action: "status" }, t.signal);
      await perform(target, { action: "status" }, t.signal);
      assert.equal(legacy, 2);
      assert.equal(dispatched, 0);
    } else {
      await assert.rejects(target.invoke({ action: "click" }, stop.signal), failure === "cancel" ? /cancelled/ : /32 MiB/);
      assert.equal(dispatched, 1);
      assert.equal(legacy, 0);
    }
    assert.equal(attempts, 1);
  }
});

test("live isolated X11: capture and XTEST detection need neither ImageMagick nor xdpyinfo", {
  skip: process.env.PI_TEST_COMPUTER_X11 !== "1" || process.platform !== "linux", timeout: 15_000,
}, async t => {
  const dir = await mkdtemp(join(tmpdir(), "computer-use-path-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  for (const cmd of ["xrandr", "xdotool", "xprop", "xwininfo", "xmodmap"]) {
    await symlink(execFileSync("which", [cmd], { encoding: "utf8" }).trim(), join(dir, cmd));
  }
  const helper = await readFile(new URL("../extensions/computer-use/helpers/linux.py", import.meta.url), "utf8");
  const invoke = (request: object) => execFileSync("/usr/bin/python3", ["-I", "-"], {
    input: helper.replace("__REQUEST__", Buffer.from(JSON.stringify(request)).toString("base64")),
    env: { ...process.env, PATH: dir, GDK_SCALE: "2" }, timeout: 5000,
  });
  const status = JSON.parse(invoke({ action: "status" }).toString());
  assert.ok(status.capture && status.mouse && status.keyboard);
  assert.deepEqual(status.notes, []);
  const image = PNG.sync.read(invoke({ action: "screenshot", x: 20, y: 40, width: 51, height: 23 }));
  assert.deepEqual([image.width, image.height], [51, 23]);
  await rm(join(dir, "xrandr"));
  assert.throws(() => invoke({ action: "status" }), /Missing xrandr.*x11-xserver-utils/);
});

test("live isolated X11: one remote process serves timed motion, clicks and binary captures until EOF", {
  skip: process.env.PI_TEST_COMPUTER_X11 !== "1" || process.platform !== "linux", timeout: 15_000,
}, async t => {
  const runner = new RemoteProcessRunner();
  let processes = 0, exits = 0;
  const target = createTarget({ kind: "remote", target: "devbox", platform: "unix", shell: "sh", duplex: true,
    async run(command, options) {
      const helper = command !== "uname -s";
      if (helper) processes++;
      const result = await runner.run({ file: "/bin/sh", args: ["-c", command], env: process.env }, options);
      if (helper) exits++;
      return result;
    },
  }, true);
  t.after(() => target.close?.());
  const invoke = (args: Args) => perform(target, args, t.signal);
  await invoke({ action: "move", mode: "instant", x: 52, y: 90 });
  const start = performance.now();
  const result = await invoke({ action: "click", x: 53, y: 90, durationMs: 110, moveSteps: 1, holdMs: 100,
    captureAfter: { x: "cursor.x", y: 90, width: 90, height: 75 }, settleMs: 30 });
  assert.ok(performance.now() - start >= 235);
  assert.equal(result.png?.readUInt32BE(16), 90);
  assert.equal((result.data as any).area.x, 53);
  const strokes = await invoke({ action: "sequence", steps: [
    { action: "drag", x: 60, y: 90, toX: 120, toY: 110, durationMs: 120 },
    { action: "drag", x: 60, y: 120, toX: 140, toY: 130, durationMs: 120 },
  ] });
  assert.equal((strokes.data as any).completed, 2);
  assert.deepEqual((strokes.data as any).cursor, { x: 140, y: 130 });
  const root = execFileSync("xwininfo", ["-root"], { encoding: "utf8" }).match(/Window id: (0x[0-9a-f]+)/i)![1];
  await assert.rejects(target.invoke({ action: "move", guard: { id: root, title: "stale" } }, t.signal), /Window changed/);
  await invoke({ action: "status" });
  assert.equal(processes, 1);
  assert.equal(exits, 0);
  await target.close?.();
  assert.equal(exits, 1);
  await assert.rejects(invoke({ action: "status" }), /session closed/);
});

test("native macOS helper typechecks against the installed SDK", {
  skip: process.platform !== "darwin",
}, () => {
  for (const helper of ["macos.swift", "overlay-macos.swift"]) {
    const file = fileURLToPath(new URL("../extensions/computer-use/helpers/" + helper, import.meta.url));
    execFileSync("xcrun", ["swiftc", "-typecheck", file], { timeout: 120_000 });
  }
});

test("live isolated Windows: default full-screen PNG preserves the pixels under the pointer and the banner", {
  skip: process.platform !== "win32" || process.env.PI_TEST_COMPUTER_WIN32_LIVE !== "1", timeout: 45_000,
}, async t => {
  const target = createTarget(undefined, true);
  const hud = new Takeover();
  t.after(async () => { await hud.close(); await target.close?.(); });
  const d = (await perform(target, { action: "status" }, t.signal)).data as Desktop;
  const m = d.monitors.find(m => m.primary)!;
  const cursor = d.cursor!;
  const pointer = { x: cursor.x - 64, y: cursor.y - 64, width: 128, height: 128 };
  const banner = { x: m.x + Math.floor(m.width / 2) - 50, y: m.y, width: 100, height: 110 };
  assert.ok(pointer.x >= m.x && pointer.y >= m.y && pointer.x + 128 <= m.x + m.width && pointer.y + 128 <= m.y + m.height,
    "Place the test pointer on the primary monitor at least 64 pixels from any edge");
  const shot = async (args: Args) => {
    const { data, png } = await perform(target, args, t.signal, undefined, hud);
    assert.deepEqual((data as Desktop).cursor, cursor);
    const image = PNG.sync.read(png!);
    const { area } = data as { area: typeof pointer };
    return [pointer, banner].map(rect => {
      const pixels = new PNG({ width: rect.width, height: rect.height });
      PNG.bitblt(image, pixels, rect.x - area.x, rect.y - area.y, rect.width, rect.height, 0, 0);
      assert.ok(pixels.data.every((byte, i) => i % 4 !== 3 || byte === 255), "screen pixels must be opaque");
      return pixels.data;
    });
  };
  const before = await shot({ action: "screenshot" });
  await hud.show(target, d, t.signal);
  for (const args of [{ action: "screenshot" }, { action: "screenshot", scope: "all" },
    { action: "sequence", steps: [{ action: "wait", ms: 20 }], captureAfter: true }] as Args[]) {
    const actual = await shot(args);
    assert.ok(actual[0].equals(before[0]), "the cursor or its halo leaked into the full-screen PNG");
    assert.ok(actual[1].equals(before[1]), "the banner leaked into the full-screen PNG");
  }
});

test("Windows script encodes opaque RGB in plain and inline PNGs without reading the desktop", {
  skip: process.platform !== "win32", timeout: 30_000,
}, async () => {
  const src = await readFile(new URL("../extensions/computer-use/helpers/windows.ps1", import.meta.url), "utf8");
  // Use the real bitmap, encoder and response writer, substituting only the DC
  // read. An odd width exercises 24-bit row padding. Never touch the screen.
  const capture = src.match(/function Write-Capture\([\s\S]*?(?=function Read-UiaItem)/)![0]
    .replace(/\$g\.CopyFromScreen\([^\r\n]+\)/, `
      if ($bmp.PixelFormat -ne [Drawing.Imaging.PixelFormat]::Format24bppRgb) { throw 'Unexpected alpha channel' }
      $g.Clear([Drawing.Color]::FromArgb(10, 20, 30))`);
  assert.doesNotMatch(capture, /CopyFromScreen/);
  const script = `
    $ErrorActionPreference = 'Stop'
    Add-Type -AssemblyName System.Drawing
    function Assert-Control {}
    $state = $null
    $area = @{x=-4; y=2; width=73; height=31}
    $outputStream = [IO.MemoryStream]::new()
    ${capture}
    $serving = $false
    Write-Capture $area $null
    [Console]::WriteLine([Convert]::ToBase64String($outputStream.ToArray()))
    $outputStream.SetLength(0)
    $serving = $true
    Write-Capture $area ([byte[]](123,125,10))
    [Console]::WriteLine([Convert]::ToBase64String($outputStream.ToArray()))
  `;
  const output = execFileSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-EncodedCommand",
    Buffer.from(script, "utf16le").toString("base64")], { encoding: "utf8", timeout: 25_000 });
  const [raw, inline] = output.trim().split(/\r?\n/).map(s => Buffer.from(s, "base64"));
  assert.deepEqual(inline, Buffer.concat([Buffer.from(`PI1 ${raw.length + 3}\n{}\n`), raw]));
  const image = PNG.sync.read(raw);
  assert.equal(image.width, 73);
  assert.equal(image.height, 31);
  assert.deepEqual(image.data, Buffer.alloc(73 * 31 * 4, Buffer.from([10, 20, 30, 255])));
});

test("Windows script confirms exclusion of every layer after composition and rejects blackout or stale affinity", {
  skip: process.platform !== "win32" && !process.env.PI_TEST_PWSH,
}, async () => {
  const src = await readFile(new URL("../extensions/computer-use/helpers/overlay-windows.ps1", import.meta.url), "utf8");
  const code = src.match(/Add-Type -TypeDefinition @'\r?\n([\s\S]*?)\r?\n'@/)![1];
  const mocked = code.replace(/\[DllImport\([^\n]+?\)\] (.*?)extern ([^;]+);/g, (_, prefix, signature: string) => {
    const stub = prefix + signature;
    if (signature.startsWith("bool SetWindowDisplayAffinity(")) return stub + " { return affinity == 0x11; }";
    if (signature.startsWith("bool GetWindowDisplayAffinity(")) return stub + " { affinity = (uint)h.ToInt32(); return true; }";
    if (signature.startsWith("int DwmFlush(")) return "public static int fail; " + stub + " { return fail; }";
    return stub + " { throw new NotSupportedException(); }";
  });
  assert.doesNotMatch(mocked, /DllImport|\bextern\b/);
  const script = `
    $ErrorActionPreference='Stop'
    Add-Type -TypeDefinition ([Console]::In.ReadToEnd())
    if (![VisualNative]::Exclude([IntPtr]17)) { throw 'Missing exclusion' }
    if ([VisualNative]::Exclude([IntPtr]1)) { throw 'Accepted WDA_MONITOR' }
    if (![VisualNative]::CaptureReady([IntPtr[]]@(17,17))) { throw 'Expected two excluded layers' }
    if ([VisualNative]::CaptureReady([IntPtr[]]@(17,0))) { throw 'Accepted stale cursor layer' }
    if ([VisualNative]::CaptureReady([IntPtr[]]@())) { throw 'Accepted missing layers' }
    [VisualNative]::fail = -1
    if ([VisualNative]::CaptureReady([IntPtr[]]@(17,17))) { throw 'Ignored composition failure' }
  `;
  execFileSync(process.env.PI_TEST_PWSH || "powershell.exe", ["-NoProfile", "-NonInteractive", "-EncodedCommand",
    Buffer.from(script, "utf16le").toString("base64")], { input: mocked, timeout: 30_000 });
});

test("Windows sends the approach and stroke as uncoalesced input without an extra press", {
  skip: process.platform !== "win32" && !process.env.PI_TEST_PWSH,
}, async () => {
  // Compile the real input builder, but replace every native import. Never
  // move the developer's pointer, even if an old cursor-warp path returns.
  const helper = await readFile(new URL("../extensions/computer-use/helpers/windows.ps1", import.meta.url), "utf8");
  const native = helper.match(/Add-Type -TypeDefinition @'\r?\n([\s\S]*?)\r?\n'@/)![1];
  const source = native.replace(/\[DllImport\([^\n]+?\)\] (.*?)extern ([^;]+);/g, (_, prefix, signature: string) => {
    const stub = prefix + signature;
    if (signature.startsWith("int GetSystemMetrics(")) return stub + " { return index < 78 ? -512 : 1024; }";
    if (signature.startsWith("uint SendInput(")) return stub + ` {
        foreach (Input e in events) {
            Mouse m = e.data.mouse;
            Console.WriteLine(m.flags + ":" + m.x + ":" + m.y);
        }
        return count;
    }`;
    return stub + " { throw new NotSupportedException(); }";
  });
  assert.doesNotMatch(source, /DllImport|\bextern\b/);
  const script = `
    $ErrorActionPreference = 'Stop'
    Add-Type -TypeDefinition ([Console]::In.ReadToEnd())
    [DesktopNative]::Move(-512, 0)
    [DesktopNative]::Pointer(-512, 0, 2, 0, 0)
    [DesktopNative]::Move(511, 0)
    [DesktopNative]::Release(4)
  `;
  const events = execFileSync(process.env.PI_TEST_PWSH || "powershell.exe", ["-NoProfile", "-NonInteractive", "-EncodedCommand",
    Buffer.from(script, "utf16le").toString("base64")], { input: source, encoding: "utf8", timeout: 30_000 });
  assert.deepEqual(events.trim().split(/\r?\n/), [
    `${0xe001}:32:32800`, `${0xc001}:32:32800`, "2:0:0", `${0xe001}:65504:32800`, "4:0:0",
  ]);
});

test("Windows arrow eases instant jumps, retargets without queuing, and yields to real movement", {
  skip: process.platform !== "win32" && !process.env.PI_TEST_PWSH,
}, async () => {
  const src = await readFile(new URL("../extensions/computer-use/helpers/overlay-windows.ps1", import.meta.url), "utf8");
  const code = src.match(/Add-Type -TypeDefinition @'\r?\n([\s\S]*?)\r?\n'@/)![1];
  const script = `
    $ErrorActionPreference='Stop'
    Add-Type -TypeDefinition ([Console]::In.ReadToEnd())
    $ms = [Diagnostics.Stopwatch]::Frequency / 1000
    $p = [VisualNative+Point]::new(); $p.x = 400; $p.y = -200
    function Tip($prev,$goal,$stamp,$now) {
      $v = [VisualNative]::Glide($p, $prev, 0, $goal, -200, ($stamp*$ms), ($now*$ms))
      $v.x
    }
    Tip 0 400 1 1
    Tip 0 400 1 41
    Tip 300 400 1 81
    $p.x = 800; Tip 400 800 101 101
    $p.x = 200; Tip 400 200 111 111
    Tip 400 200 111 151
    $p.x = 193; Tip 250 200 111 152
    $p.x = 200; Tip 193 200 111 153
    $p.x = 900; Tip 200 900 160 280
    $p.x = 500; Tip 900 500 300 340
  `;
  const out = execFileSync(process.env.PI_TEST_PWSH || "powershell.exe", ["-NoProfile", "-NonInteractive", "-EncodedCommand",
    Buffer.from(script, "utf16le").toString("base64")], { input: code, encoding: "utf8", timeout: 30_000 });
  assert.deepEqual(out.trim().split(/\s+/).map(Number), [0, 300, 400, 400, 400, 250, 193, 200, 900, 600]);
});

test("Windows guard refuses Session 0, disconnection, lock and a mid-gesture desktop switch", {
  skip: process.platform !== "win32" && !process.env.PI_TEST_PWSH,
}, async () => {
  const guard = await readFile(new URL("../extensions/computer-use/helpers/session-windows.cs", import.meta.url), "utf8");
  // Replace all OS interaction, including the process identity. No actual session switch.
  const source = `using System; using System.Runtime.InteropServices;\n` + guard.replace(
    /\[DllImport\([\s\S]*?extern void WTSFreeMemory\(IntPtr data\);/, `
      public static int session=7, state=0, flags=1, input=1, freed=0;
      public static string desktop="Default";
      static uint GetCurrentThreadId() { return 1; }
      static IntPtr GetThreadDesktop(uint thread) { return IntPtr.Zero; }
      static bool GetInfo(IntPtr h, int n, out int answer, int size, out int needed) {
          answer=input; needed=4; return n==6;
      }
      static bool GetName(IntPtr h, int n, System.Text.StringBuilder name, int size, out int needed) {
          name.Append(desktop); needed=16; return n==2;
      }
      static bool WTSQuerySessionInformationW(IntPtr h, int id, int n, out IntPtr data, out int size) {
          size=20; data=Marshal.AllocHGlobal(size);
          Marshal.Copy(new int[]{1,0,id,state,flags},0,data,5); return n==25;
      }
      static void WTSFreeMemory(IntPtr data) { Marshal.FreeHGlobal(data); freed++; }`)
    .replace(/static readonly int session = [^;]+;/, "").replace("Environment.UserInteractive", "true");
  assert.doesNotMatch(source, /DllImport|\bextern\b/);
  const script = `
    $ErrorActionPreference='Stop'
    Add-Type -TypeDefinition ([Console]::In.ReadToEnd())
    function Blocked($call,$why) {
      try { & $call } catch { if ($_.Exception.Message -match $why) { return }; throw }
      throw "Guard allowed $why"
    }
    [SessionGuard]::session=0; Blocked { [SessionGuard]::Begin(0) } 'Session 0'
    [SessionGuard]::session=7; Blocked { [SessionGuard]::Begin(8) } 'session changed'
    [SessionGuard]::desktop='Other'; Blocked { [SessionGuard]::Begin(7) } 'Default desktop'
    [SessionGuard]::desktop='Default'; [SessionGuard]::state=4; Blocked { [SessionGuard]::Begin(7) } 'disconnected'
    [SessionGuard]::state=0; [SessionGuard]::flags=0; Blocked { [SessionGuard]::Begin(7) } 'locked'
    [SessionGuard]::flags=1; [SessionGuard]::Begin(7)
    [SessionGuard]::input=0; Blocked { [SessionGuard]::Check() } 'switched'
    if ([SessionGuard]::freed -ne 3) { throw 'WTS buffer was not released' }
  `;
  const output = execFileSync(process.env.PI_TEST_PWSH || "powershell.exe", ["-NoProfile", "-NonInteractive", "-EncodedCommand",
    Buffer.from(script, "utf16le").toString("base64")], { input: source, encoding: "utf8", timeout: 30_000 });
  assert.equal(output.trim(), "7");
});

test("native Windows PowerShell parses both helpers and compiles their interop bindings", {
  skip: process.platform !== "win32" && !process.env.PI_TEST_PWSH,
}, async () => {
  const script = `
    $ErrorActionPreference = 'Stop'
    $errors = $null
    $src = [Console]::In.ReadToEnd()
    $ast = [Management.Automation.Language.Parser]::ParseInput($src, [ref]$null, [ref]$errors)
    if ($errors) { throw ($errors | Out-String) }
    $commands = $ast.FindAll({
        param($item)
        $item -is [Management.Automation.Language.CommandAst] -and $item.GetCommandName() -eq 'Add-Type'
    }, $true)
    $code = ($commands | Where-Object { $_.Extent.Text -match 'DesktopNative' })[0].CommandElements[-1].Value
    Add-Type -TypeDefinition $code
    [void][DesktopNative]
  `;
  const guard = await readFile(new URL("../extensions/computer-use/helpers/session-windows.cs", import.meta.url), "utf8");
  for (const helper of ["windows.ps1", "overlay-windows.ps1"]) {
    const input = (await readFile(new URL("../extensions/computer-use/helpers/" + helper, import.meta.url), "utf8"))
      .replace("// __SESSION_GUARD__", () => guard);
    const check = helper.startsWith("overlay") ? script.replaceAll("DesktopNative", "VisualNative") : script;
    execFileSync(process.env.PI_TEST_PWSH || "powershell.exe", ["-NoLogo", "-NoProfile", "-NonInteractive", "-EncodedCommand",
      Buffer.from(check, "utf16le").toString("base64")], { input, timeout: 30_000 });
  }
});

test("manual sessions follow the shared cursor, end with the agent and respect Esc in the next session", async t => {
  const h = harness();
  t.after(h.shutdown);
  const requests: any[] = [];
  const active = mockRemote(requests);
  registerWorkspaceExec(h.pi, () => active);
  const actions = () => requests.map(r => r.action);
  await h.command("view");
  await h.run({ action: "windows" });
  const observed = JSON.parse((await h.run({ action: "screenshot" })).content[0].text);
  assert.deepEqual(observed.systemCursor, desktop.cursor);
  assert.deepEqual(actions().slice(0, 3), ["status", "overlay", "windows"]);
  await h.command("control");
  const overlay = requests.at(-1);
  assert.equal(overlay.action, "overlay");
  assert.deepEqual(overlay.start, observed.cursor);
  await assert.rejects(h.command("preview"), /already active/);
  const move = { action: "move", x: -500, y: -200 } as const;
  await h.run(move);
  assert.deepEqual(requests.at(-1).motion, travel(overlay.start, move));
  active.moveMouse(123, 80);
  const shot = JSON.parse((await h.run({ action: "screenshot" })).content[0].text);
  assert.deepEqual(shot.cursor, { x: 123, y: 80 });
  assert.deepEqual(shot.systemCursor, shot.cursor);
  assert.equal(requests.at(-1).lease, overlay.lease);
  await h.end();
  assert.equal(actions().at(-1), "closed");
  const click = { action: "click", x: "cursor.x + 650", y: 240 } as const;
  await h.run(click);
  const command = requests.at(-1);
  assert.equal(command.x, 773);
  assert.deepEqual(command.motion, travel(shot.cursor, { x: 773, y: 240 }, "quick"));
  const next = requests.filter(r => r.action === "overlay").at(-1);
  assert.notEqual(next.lease, overlay.lease);
  assert.equal(command.lease, next.lease);
  const queued = h.run(move);
  next.escape();
  await assert.rejects(queued, /access or workspace changed/);
  await h.end();
  await h.run({ action: "stop" });
  await assert.rejects(h.run({ action: "start" }), /stopped/);
  await assert.rejects(h.run(move), /stopped/);
  await h.command("preview");
  assert.equal(requests.at(-1).preview, true);
  assert.ok(requests.at(-1).path.some((p: any) => p.angle !== 0 && p.x < 0));
  await h.command("stop");
  assert.deepEqual(actions().slice(-3), ["status", "overlay", "closed"]);
  await assert.rejects(h.run(move), /stopped/);
});

test("reordered monitor data preserves the indicator until screen geometry actually changes", async t => {
  const requests: any[] = [];
  const h = harness();
  t.after(h.shutdown);
  const remote = mockRemote(requests);
  registerWorkspaceExec(h.pi, () => remote);
  const target = resolveTarget(h.pi, h.ctx.cwd);
  const indicator = new Takeover();
  t.after(() => indicator.close());
  await indicator.show(target, desktop, t.signal);
  const original = indicator.lease;
  const monitors = [...desktop.monitors].reverse().map(({ primary, id, x, y, width, height }) =>
    ({ height, width, y, x, primary, id }));
  await indicator.show(target, { ...desktop, monitors }, t.signal);
  assert.equal(indicator.lease, original);
  assert.deepEqual(requests.map(r => r.action), ["overlay"]);
  monitors[0].width += 20;
  await indicator.show(target, { ...desktop, monitors }, t.signal);
  assert.notEqual(indicator.lease, original);
  assert.deepEqual(requests.map(r => r.action), ["overlay", "closed", "overlay"]);
});

test("automatic indicators close on agent end and all indicators close on abort or workspace switch", async t => {
  const requests: any[] = [];
  const h = harness();
  t.after(h.shutdown);
  const remote = mockRemote(requests);
  registerWorkspaceExec(h.pi, () => remote);
  const target = resolveTarget(h.pi, h.ctx.cwd);
  const indicator = new Takeover();
  const scope = new AbortController();
  await indicator.show(target, desktop, scope.signal);
  scope.abort();
  await indicator.close();
  assert.equal(requests.at(-1).action, "closed");
  h.start();
  const move = { action: "move", x: 23, y: 38 } as const;
  await h.run(move);
  await h.end();
  assert.equal(requests.at(-1).action, "closed");
  await h.command("control");
  await h.command("view");
  assert.deepEqual(requests.slice(-3).map(r => r.action), ["closed", "status", "overlay"]);
  await h.command("control");
  h.bus.emit("ssh-remote:environment", { action: "connect", status: "started" });
  await delay(0);
  assert.equal(requests.at(-1).action, "closed");
});

test("live isolated X11: captures exclude visible indicator windows without unmapping them", {
  skip: process.env.PI_TEST_COMPUTER_X11 !== "1" || process.platform !== "linux", timeout: 15_000,
}, async t => {
  const target = createTarget();
  const indicator = new Takeover();
  t.after(() => indicator.close());
  const d = (await perform(target, { action: "status" }, t.signal)).data as Desktop;
  const monitor = d.monitors.find(m => m.primary) ?? d.monitors[0];
  const x = monitor.x + Math.floor(monitor.width / 2);
  const y = monitor.y;
  const app = spawn("xmessage", ["-title", "Under the banner", "-geometry", "400x180+" + (x - 200) + "+" + y,
    "-bg", "#999922", "Test content"], { stdio: "ignore" });
  t.after(() => { app.kill(); });
  execFileSync("xdotool", ["search", "--sync", "--onlyvisible", "--name", "^Under the banner$"], { timeout: 3000 });
  execFileSync("xdotool", ["mousemove", String(x), String(y + 26)]);
  await delay(200);
  const area = { action: "screenshot", x: x - 140, y, width: 280, height: 80 } as const;
  const pixels = async () => execFileSync("convert", ["png:-", "-depth", "8", "rgb:-"],
    { input: (await perform(target, area, t.signal, undefined, indicator)).png });
  const visible = () => execFileSync("xdotool", ["search", "--onlyvisible", "--name", "^Pi Computer Use HUD$"],
    { encoding: "utf8" }).trim().split(/\s+/).sort();
  const before = await pixels();
  await indicator.show(target, d, t.signal);
  await delay(120);
  const ids = visible();
  assert.ok(ids.length >= 6);
  const events: string[] = [];
  for (const id of ids) {
    const observer = spawn("xev", ["-id", id, "-event", "structure"]);
    t.after(() => { observer.kill(); });
    observer.stdout.on("data", data => events.push(data.toString()));
  }
  await delay(100);
  const actual = execFileSync("import", ["-silent", "-window", "root", "-crop",
    "280x80+" + area.x + "+" + area.y, "+repage", "-depth", "8", "rgb:-"]);
  assert.equal(actual.length, before.length);
  assert.ok(!actual.equals(before), "the user must see the banner over the application");
  for (let i = 0; i < 3; i++) assert.ok((await pixels()).equals(before), "the model must see the application");
  assert.deepEqual(visible(), ids);
  assert.doesNotMatch(events.join(""), /UnmapNotify|MapNotify/);
});

test("physical pointer and AI share one hotspot, capture excludes the indicator and Esc exits", {
  skip: process.env.PI_TEST_COMPUTER_X11 !== "1" || process.platform !== "linux", timeout: 15_000,
}, async t => {
  const target = createTarget(undefined, true);
  t.after(() => target.close?.());
  const exits: string[] = [];
  const indicator = new Takeover(reason => exits.push(reason));
  t.after(() => indicator.close());
  const invoke = (args: Args) => perform(target, args, t.signal, d => indicator.show(target, d, t.signal), indicator);
  const d = (await invoke({ action: "status" })).data as Desktop;
  const area = { action: "screenshot", x: "monitor.centerX - 100", y: 12, width: 200, height: 30 } as const;
  const pixels = async () => execFileSync("convert", ["png:-", "-depth", "8", "rgb:-"], { input: (await invoke(area)).png });
  const before = await pixels();
  await indicator.show(target, d, t.signal);
  const lease = indicator.lease;
  const verifyTip = async (x: number, y: number) => {
    const where = "40x40+" + (x - 20) + "+" + (y - 20);
    for (let i = 0; i < 30; i++) {
      if (execFileSync("xwininfo", ["-root", "-tree"], { encoding: "utf8" }).includes(where)) return;
      await delay(20);
    }
    assert.fail("No custom cursor at the system hotspot " + where);
  };
  execFileSync("xdotool", ["mousemove", "190", "240"]);
  await verifyTip(190, 240);
  const moving = invoke({ action: "move", x: "cursor.x - 100", y: "cursor.y + 120" });
  await delay(280);
  execFileSync("xdotool", ["mousemove", "260", "220"]);
  const result = (await moving).data as Desktop;
  assert.deepEqual(result.cursor, { x: 90, y: 360 });
  assert.deepEqual(result.systemCursor, result.cursor);
  await verifyTip(90, 360);
  execFileSync("xdotool", ["mousemove", "380", "180"]);
  await verifyTip(380, 180);
  assert.deepEqual(((await invoke({ action: "status" })).data as Desktop).cursor, { x: 380, y: 180 });
  assert.ok((await pixels()).equals(before), "screenshot includes the indicator");
  execFileSync("xdotool", ["mousemove", "295", "190"]);
  await verifyTip(295, 190);
  assert.equal(indicator.lease, lease);
  const held = () => execFileSync("xinput", ["query-state", "Virtual core XTEST pointer"],
    { encoding: "utf8" }).includes("button[1]=down");
  const cancelled = assert.rejects(invoke({ action: "sequence", steps: [
    { action: "mousedown", x: 295, y: 190, modifiers: ["shift"] }, { action: "wait", ms: 2000 },
    { action: "move", x: 420, y: 400 }, { action: "mouseup" },
  ] }), /control stopped/);
  for (let i = 0; i < 60 && !held(); i++) await delay(20);
  assert.ok(held(), "the test must interrupt a held system button");
  const keyboardState = () => execFileSync("xinput", ["query-state", "Virtual core XTEST keyboard"], { encoding: "utf8" });
  assert.match(keyboardState(), /key\[\d+\]=down/);
  execFileSync("xdotool", ["keydown", "Escape"]);
  try {
    for (let i = 0; i < 40 && !exits.length; i++) await delay(20);
  } finally {
    execFileSync("xdotool", ["keyup", "Escape"]);
  }
  assert.deepEqual(exits, ["Esc"]);
  await cancelled;
  assert.equal(held(), false, "Esc must release the system button");
  assert.doesNotMatch(keyboardState(), /key\[\d+\]=down/, "Esc must release the gesture modifier");
  await indicator.close();
  assert.equal(indicator.lease, undefined);
  assert.doesNotMatch(execFileSync("xwininfo", ["-root", "-tree"], { encoding: "utf8" }), /Pi Computer Use HUD/);
});
