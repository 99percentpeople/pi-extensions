import { setTimeout as delay } from "node:timers/promises";
import { StringEnum } from "@earendil-works/pi-ai";
import { Type, type Static } from "typebox";
import { geometry, isRect, type Desktop } from "./coordinates.ts";
import { chord, typing } from "./keyboard.ts";
import { planSequence, pointerCommand, sequenceWindow } from "./sequence.ts";
import type { Target } from "./transport.ts";
import { checkComparison, eventResult, frame, inputWait, verified, waitUntil, type Result } from "./observe.ts";

function choices<const T extends readonly string[]>(values: T, description: string) {
  return Type.Unsafe<T[number]>(StringEnum([...values], { description }));
}
const coord = Type.Optional(Type.Union([Type.Integer(), Type.String({ maxLength: 128 })], {
  description: "Absolute screen integer or arithmetic expression, e.g. window.x + 20",
}));
const waitMs = Type.Optional(Type.Integer({ minimum: 0, maximum: 5000, description: "Pause in milliseconds, only for wait." }));
const captureOptions = Type.Object({
  scope: Type.Optional(choices(["monitor", "all", "region", "window"], "Capture scope, inferred from the specified fields.")),
  monitor: Type.Optional(Type.String({ minLength: 1 })), window: Type.Optional(Type.String({ minLength: 1 })),
  x: coord, y: coord, width: coord, height: coord,
}, { additionalProperties: false });
const pointer = {
  x: coord, y: coord,
  modifiers: Type.Optional(Type.Array(choices(["shift", "ctrl", "alt"], "Modifier key"), { minItems: 1, maxItems: 3, uniqueItems: true,
    description: "Hold for this click, doubleclick, scroll, drag or mousedown through mouseup only. Do not set on moves. Windows requires the indicator." })),
  mode: Type.Optional(choices(["smooth", "instant"], "Default smooth. Instant moves the real pointer immediately; only the visual arrow briefly glides. A sequence can set the default for its steps.")),
  durationMs: Type.Optional(Type.Integer({ minimum: 1, maximum: 5000, description: "Movement duration in ms. Use mode instant instead for no animation." })),
  moveSteps: Type.Optional(Type.Integer({ minimum: 1, maximum: 240, description: "Number of motion samples including the destination." })),
  easing: Type.Optional(choices(["linear", "easeInOut"], "Motion curve. Default easeInOut.")),
  holdMs: Type.Optional(Type.Integer({ minimum: 0, maximum: 5000, description: "Time to hold each click before releasing, in ms." })),
  button: Type.Optional(choices(["left", "right", "middle"], "Default left. mouseup inherits the held button.")),
  count: Type.Optional(Type.Integer({ minimum: 1, maximum: 2, description: "Click count. Use 2 for double-click." })),
  delta: Type.Optional(Type.Integer({ minimum: -50, maximum: 50, description: "Scroll steps. Positive down, negative up." })),
};
const keyboard = {
  focusId: Type.Optional(Type.String({ minLength: 1, maxLength: 512, description: "Expected keyboard target from focus. Use with type or key to reject stale focus." })),
  text: Type.Optional(Type.String({ minLength: 1, maxLength: 1024, description: "Literal text for type. LF/CRLF may send Enter and submit a form or command. Use only in a verified multiline editor. Use key for Tab." })),
  typeDelayMs: Type.Optional(Type.Integer({ minimum: 0, maximum: 1000, description: "Requested spacing in ms between Unicode characters for type. Omit for native speed." })),
  key: Type.Optional(Type.String({ minLength: 1, maxLength: 64, description: "One key or combination, e.g. Enter, Shift+Tab, Ctrl+A, Cmd+Left." })),
};
const step = Type.Object({
  action: choices(["drag", "mousedown", "move", "mouseup", "click", "doubleclick", "scroll", "wait", "key", "type"],
    "drag requires x,y,toX,toY. move requires x,y. mousedown, click, doubleclick and scroll may omit both for the current pointer. Pair each mousedown with mouseup. wait needs ms."),
  window: Type.Optional(Type.String({ minLength: 1, description: "Pointer steps only. Binds window.* and guards the entire sequence. Use one window ID per sequence." })),
  monitor: Type.Optional(Type.String({ minLength: 1, description: "Override monitor.* for this step, including both ends of a drag." })),
  toX: coord, toY: coord,
  ...pointer, ...keyboard,
  ms: waitMs,
}, { additionalProperties: false });
const changeThresholds = {
  minChangedPixels: Type.Optional(Type.Integer({ minimum: 1, maximum: 9000000, description: "Minimum changed pixels. Default 1." })),
  minChangedWidth: Type.Optional(Type.Integer({ minimum: 1, description: "Minimum width in pixels of the change bounds, not a continuity check." })),
  minChangedHeight: Type.Optional(Type.Integer({ minimum: 1, description: "Minimum height in pixels of the change bounds." })),
};
const control = Type.Optional(Type.Object({
  name: Type.Optional(Type.String({ minLength: 1, maxLength: 160 })),
  automationId: Type.Optional(Type.String({ minLength: 1, maxLength: 160 })),
  role: Type.Optional(Type.String({ pattern: "^ControlType\\.[A-Za-z]+$" })),
  enabled: Type.Optional(Type.Boolean()), selected: Type.Optional(Type.Boolean()),
  toggle: Type.Optional(choices(["On", "Off", "Indeterminate"], "Expected TogglePattern state.")),
}, { additionalProperties: false, description: "Windows UIA: exact name or automationId and optional role from inspect. For controlState also specify enabled, selected or toggle." }));
export const parameters = Type.Object({
  action: choices(["status", "start", "stop", "windows", "focus", "screenshot", "move", "click", "doubleclick", "sequence", "scroll", "wait", "waitUntil", "type", "key", "inspect", "uia", "tabs", "dom"],
    "start opens a session, stop ends it. sequence runs ordered input steps on the target. focus reads the keyboard target."),
  steps: Type.Optional(Type.Array(step, { minItems: 1, maxItems: 128, description: "For sequence only, up to 128 steps and 18 seconds estimated input. x, y, toX and toY accept expressions such as window.x + 20 or screen.centerY. Set window ID for window.*. Use drag for straight strokes; mousedown, moves and mouseup for paths." })),
  scope: Type.Optional(choices(["monitor", "all", "region", "window"], "Screenshot scope. Defaults to primary monitor, or infers region/window from fields.")),
  monitor: Type.Optional(Type.String({ minLength: 1, description: "Monitor ID from status, for capture or monitor variables." })),
  window: Type.Optional(Type.String({ minLength: 1, description: "ID from windows or focus. For typing, require this window to already have focus." })),
  ...pointer, ...keyboard, width: coord, height: coord, ms: waitMs,
  element: Type.Optional(Type.String({ pattern: "^uia:[a-f0-9]{24}$", description: "For uia, use the exact element reference from inspect in the same foreground window." })),
  operation: Type.Optional(choices(["invoke", "toggle", "select"], "For uia only. Choose an operation listed by inspect. No mouse fallback.")),
  captureAfter: Type.Optional(Type.Union([Type.Boolean(), captureOptions], {
    description: "After input or wait, return a PNG. true uses the specified window or monitor; use an object for another area.",
  })),
  settleMs: Type.Optional(Type.Integer({ minimum: 0, maximum: 5000, description: "Pause after input, before capture. Defaults to 150 with captureAfter, otherwise 0." })),
  verifyChange: Type.Optional(Type.Boolean({ description: "For input with captureAfter, compare the same area before and after. No retry." })),
  diffOnly: Type.Optional(Type.Boolean({ description: "With verifyChange, show only the changed bounding box; no PNG if identical." })),
  ...changeThresholds,
  verifyRegions: Type.Optional(Type.Array(Type.Object({
    x: Type.Integer(), y: Type.Integer(), width: Type.Integer({ minimum: 1 }), height: Type.Integer({ minimum: 1 }), ...changeThresholds,
  }, { additionalProperties: false }), { minItems: 1, maxItems: 16, description: "With verifyChange only. Absolute rectangles inside captureAfter. Each must meet its own thresholds for changed:true. No retries." })),
  tolerance: Type.Optional(Type.Integer({ minimum: 0, maximum: 254, description: "Ignore RGB channel differences up to this value. Default 0." })),
  waitFor: Type.Optional(Type.Object({
    control,
    event: choices(["windowOpened", "windowClosed", "focusChanged", "foregroundChanged", "controlAppeared", "controlGone", "controlState"], "Windows only. Subscribe before input, check the new state after input. Does not retry."),
    window: Type.Optional(Type.String({ pattern: "^[0-9]{1,20}$", description: "Observed window ID. Control waits require this or the input window. Not for focusChanged." })),
    title: Type.Optional(Type.String({ minLength: 1, maxLength: 240, description: "Case-insensitive title substring. Open/close need title or window. Not for focusChanged." })),
    timeoutMs: Type.Optional(Type.Integer({ minimum: 50, maximum: 30000, description: "Wait after input, default 5000 ms. Check waitFor.matched before continuing." })),
  }, { additionalProperties: false })),
  control,
  condition: Type.Optional(choices(["window", "windowGone", "focusChanged", "changed", "stable", "controlAppeared", "controlGone", "controlState"],
    "waitUntil only. Use title or window for window conditions, previous focusId for focusChanged, captureAfter for pixel conditions.")),
  title: Type.Optional(Type.String({ minLength: 1, maxLength: 240, description: "Case-insensitive window title substring for waitUntil." })),
  timeoutMs: Type.Optional(Type.Integer({ minimum: 50, maximum: 30000, description: "waitUntil deadline, default 5000 ms." })),
  intervalMs: Type.Optional(Type.Integer({ minimum: 50, maximum: 5000, description: "Polling interval, default 250 ms. Windows event waits reconcile every 1000 ms by default." })),
  stableMs: Type.Optional(Type.Integer({ minimum: 50, maximum: 30000, description: "For stable, required quiet time, default 500 ms." })),
  tab: Type.Optional(Type.String({ minLength: 1, maxLength: 128, description: "Page ID from tabs. Required for dom." })),
  path: Type.Optional(Type.String({ minLength: 1, description: "Optional new .png file in the active workspace." })),
}, { additionalProperties: false });

export type Args = Static<typeof parameters>;
export const inputActions = new Set(["move", "click", "doubleclick", "sequence", "scroll", "type", "key", "uia"]);

function decode(data: Buffer) {
  try {
    return JSON.parse(data.toString("utf8"));
  } catch {
    throw new Error("Invalid desktop helper response");
  }
}

export async function desktop(target: Target, action: "status" | "windows" | "focus", signal: AbortSignal): Promise<Desktop> {
  const raw = decode(await target.invoke({ action }, signal));
  if (!Array.isArray(raw?.monitors) || !raw.monitors.length || !raw.monitors.every(isRect)
    || [raw.capture, raw.mouse, raw.keyboard, raw.focusAvailable, raw.listWindows, raw.uia].some(v => typeof v !== "boolean")
    || (action === "windows" && raw.listWindows && !Array.isArray(raw.windows))) {
    throw new Error("No valid desktop detected");
  }
  // The bridge reports observed capabilities. Permission guidance and the
  // public tool result are owned by the host, not three platform workers.
  const { platform, inputMonitoring, ...state } = raw;
  const d: Desktop = { ...state, notes: [] };
  if (platform === "x11" && !d.mouse) d.notes.push("XTEST unavailable");
  if (platform === "darwin") {
    if (!d.capture) d.notes.push("Grant Screen Recording permission");
    if (!d.mouse || !d.focusAvailable) d.notes.push("Grant Accessibility permission");
    if (!inputMonitoring) d.notes.push("Grant Input Monitoring permission for the Esc indicator");
  }
  if (d.windowsSessionId && !d.uia) d.notes.push("UI Automation unavailable");
  target.bindWindowsSession?.(d.windowsSessionId);
  if (action === "windows" && !d.listWindows) throw new Error("Window listing unavailable. " + d.notes.join(" "));
  return d;
}

const mapping = "Add area.x and area.y to original image pixel coordinates.";
function validatePng(png: Buffer, area: { width: number; height: number }) {
  if (png.length < 24 || !png.subarray(0, 8).equals(Buffer.from("89504e470d0a1a0a", "hex"))
    || png.readUInt32BE(16) !== area.width || png.readUInt32BE(20) !== area.height) {
    throw new Error("Capture dimensions differ from screen geometry. Run status again.");
  }
}

export async function perform(
  target: Target, args: Args, signal: AbortSignal,
  beforeInput?: (desktop: Desktop) => Promise<void>,
  session: { readonly lease?: string } = {},
): Promise<Result> {
  const { action } = args;
  if (action === "sequence") {
    const window = sequenceWindow(args);
    if (window !== args.window) args = { ...args, window };
  }
  const shot: Args | undefined = args.captureAfter ? {
    ...(args.captureAfter === true ? { window: args.window, monitor: args.monitor } : args.captureAfter), action: "screenshot",
  } : undefined;
  if (shot && args.captureAfter !== true) {
    // Only inherit selectors that the crop actually references. An unrelated
    // absolute crop must not become a window capture or gain a stale guard.
    const fields = [shot.x, shot.y, shot.width, shot.height];
    const references = (prefix: string) => fields.some(v => typeof v === "string" && v.includes(prefix));
    if (references("window.") || shot.scope === "window") shot.window ??= args.window;
    if (references("monitor.") || shot.scope === "monitor") shot.monitor ??= args.monitor;
  }
  if (args.typeDelayMs !== undefined && action !== "type") throw new Error("typeDelayMs requires type");
  if (args.modifiers !== undefined && !["click", "doubleclick", "scroll"].includes(action)) throw new Error("Use modifiers on a click, scroll or drag step");
  if (action === "uia") {
    if (!target.windowsEvents || !args.window || !/^\d{1,20}$/.test(args.window)) throw new Error("uia requires a Windows window ID");
    if (!args.element || !/^uia:[a-f0-9]{24}$/.test(args.element) || !["invoke", "toggle", "select"].includes(args.operation ?? "")) {
      throw new Error("Use an element and supported operation from inspect");
    }
    const allowed = ["action", "window", "element", "operation", "waitFor", "captureAfter", "settleMs", "path", "verifyChange", "diffOnly", ...Object.keys(changeThresholds), "verifyRegions", "tolerance"];
    if (Object.keys(args).some(k => !allowed.includes(k))) throw new Error("Unexpected uia field");
  } else if (args.element !== undefined || args.operation !== undefined) throw new Error("element and operation require uia");
  const eventWait = args.waitFor === undefined ? undefined : inputWait(args.waitFor, args.window);
  if (eventWait && !inputActions.has(action)) throw new Error("waitFor requires input");
  if (eventWait && !target.windowsEvents) throw new Error("waitFor requires Windows desktop events");
  if (action === "waitUntil") {
    return waitUntil(args, signal, {
      nativeWait: target.windowsEvents ? async wait => {
        const raw = await target.invoke({ action, eventWait: wait, lease: session.lease }, signal);
        signal.throwIfAborted();
        return { data: eventResult(decode(raw), wait) };
      } : undefined,
      capture: poll => perform(target, shot!, poll, undefined, session),
      probe: (kind, poll) => desktop(target, kind, poll),
    });
  }
  if ([args.condition, args.timeoutMs, args.intervalMs, args.stableMs, args.title, args.control].some(v => v !== undefined)) {
    throw new Error("Condition options require waitUntil");
  }
  if (args.verifyChange && (!inputActions.has(action) || !shot)) throw new Error("verifyChange requires input and captureAfter");
  if (!args.verifyChange && (args.diffOnly || args.verifyRegions !== undefined || args.minChangedPixels !== undefined ||
      args.minChangedWidth !== undefined || args.minChangedHeight !== undefined || args.tolerance !== undefined)) {
    throw new Error("Comparison options require verifyChange or a visual wait");
  }
  if (args.diffOnly && args.path) throw new Error("diffOnly cannot guarantee a PNG; omit path");
  const canCapture = inputActions.has(action) || action === "wait";
  if ((args.captureAfter !== undefined || args.settleMs !== undefined) && !canCapture) throw new Error("Use captureAfter and settleMs only with input or wait");
  if (args.path && ((action !== "screenshot" && !args.captureAfter) || !/\.png$/i.test(args.path))) throw new Error("Use path only for PNG screenshots");
  if (args.ms !== undefined && action !== "wait") throw new Error("Use ms only for wait");
  if (args.settleMs !== undefined && (!Number.isInteger(args.settleMs) || args.settleMs < 0 || args.settleMs > 5000)) throw new Error("Invalid settleMs");
  if (args.holdMs !== undefined && action !== "click" && action !== "doubleclick") throw new Error("Use holdMs only for clicks");
  if ((args.durationMs !== undefined || args.moveSteps !== undefined || args.easing !== undefined) &&
      !["move", "click", "doubleclick", "scroll", "sequence"].includes(action)) throw new Error("Motion options require a pointer action");
  let baseline: ReturnType<typeof frame> | undefined;
  // Validate the requested crop before sending any input, then resample geometry
  // after the action (the target may have moved or changed its title).
  const settleMs = args.settleMs ?? (shot && action !== "wait" ? 150 : 0);
  let afterRegion: { x: number; y: number; width: number; height: number; settleMs: number; monitors: object[] } | undefined;
  let inlinePng: Buffer | undefined;
  function checkCapture(d: Desktop) {
    if (eventWait && !d.nativeEvents) throw new Error("Windows helper does not support event waits; no input sent");
    if (!shot) return;
    if (!d.capture) throw new Error("Capture unavailable. " + d.notes.join(" "));
    const windows = d.windows ?? (d.focused ? [d.focused.window] : []);
    const area = geometry({ ...d, windows }, shot).capture();
    if (args.verifyChange) checkComparison(area, args);
    // Dynamic expressions, window crops and monitor selections must resolve
    // against a fresh post-action desktop. Only fold literal regions into input.
    if (target.inlineRegion && !shot.window && !shot.monitor && settleMs <= 1000
      && [shot.x, shot.y, shot.width, shot.height].every(Number.isSafeInteger)) {
      const monitors = d.monitors.map(({ x, y, width, height }) => ({ x, y, width, height }));
      afterRegion = { ...area, settleMs, monitors };
    }
  }
  async function sendInput(command: { action: string; [key: string]: unknown }) {
    if (args.verifyChange) {
      baseline = frame(await perform(target, shot!, signal, undefined, session), args);
      signal.throwIfAborted();
    }
    const raw = await target.invoke({ ...command, afterRegion, eventWait, lease: session.lease }, signal);
    signal.throwIfAborted();
    if (!afterRegion) return decode(raw);
    try {
      const split = raw.indexOf(10);
      if (split < 1 || split > 16384) throw new Error("Invalid capture metadata");
      inlinePng = raw.subarray(split + 1);
      validatePng(inlinePng, afterRegion);
      const result = decode(raw.subarray(0, split));
      if (!Number.isSafeInteger(result?.cursor?.x) || !Number.isSafeInteger(result?.cursor?.y)) throw new Error("Invalid capture cursor");
      return result;
    } catch (error) {
      throw new Error(`Input was dispatched but capture is invalid. Observe before retrying: ${error instanceof Error ? error.message : error}`);
    }
  }
  async function finish(data: object, observed?: unknown): Promise<Result> {
    if (eventWait) data = { ...data, waitFor: { ...eventResult(observed, eventWait), event: args.waitFor!.event } };
    if (!inlinePng && settleMs) await delay(settleMs, undefined, { signal });
    if (!shot) return { data };
    try {
      let result: Result;
      if (inlinePng && afterRegion) {
        const { x, y, width, height } = afterRegion;
        result = { data: { ...data, area: { x, y, width, height }, mapping }, png: inlinePng };
      } else {
        const capture = await perform(target, shot, signal, undefined, session);
        result = { data: { ...data, ...capture.data }, png: capture.png };
      }
      return baseline ? verified(baseline, result, args) : result;
    } catch (error) {
      signal.throwIfAborted();
      throw new Error(`Action completed but capture failed. Observe before retrying: ${error instanceof Error ? error.message : error}`);
    }
  }
  if (args.count !== undefined && action !== "click") throw new Error("Use count only for click");
  if (args.steps !== undefined && action !== "sequence") throw new Error("Use steps only for sequence");
  if (args.mode !== undefined && !["move", "click", "doubleclick", "scroll", "sequence"].includes(action)) {
    throw new Error("Use mode for movement or a sequence");
  }
  const keyboard = action === "type" || action === "key";
  if ((args.key !== undefined && action !== "key") || (args.text !== undefined && action !== "type")
    || (args.focusId !== undefined && !keyboard)) throw new Error("Use text for type, key for a shortcut and focusId only for keyboard input");
  if (action === "wait") {
    if (args.ms === undefined || !Number.isInteger(args.ms) || args.ms < 0 || args.ms > 5000) throw new Error("wait needs ms between 0 and 5000");
    await delay(args.ms, undefined, { signal });
    return finish({ waitedMs: args.ms });
  }
  if (action === "focus" || keyboard) {
    if (args.tab !== undefined) throw new Error("Keyboard actions use desktop focus. Use dom to inspect a browser tab.");
    const input = action === "type" ? typing(args.text, args.typeDelayMs).input : action === "key" ? { chord: chord(args.key) } : {};
    const d = await desktop(target, "focus", signal);
    const f = d.focused;
    if (!d.focusAvailable || !f?.focusId || !f.window?.id || !isRect(f.window)) {
      throw new Error("No keyboard focus detected. " + d.notes.join(" "));
    }
    if ((args.window !== undefined && args.window !== f.window.id)
      || (args.focusId !== undefined && args.focusId !== f.focusId)) throw new Error("Focus changed. Run focus again.");
    if (action === "focus") return { data: f };
    if (!d.keyboard) throw new Error("Keyboard input unavailable. " + d.notes.join(" "));
    if (action === "type" && f.element?.password) throw new Error("Cannot type into a protected field");
    checkCapture(shot?.window && shot.window !== f.window.id ? await desktop(target, "windows", signal) : d);
    await beforeInput?.(d);
    signal.throwIfAborted();
    const result = await sendInput({ action, ...input, focusId: f.focusId });
    if (result?.sent !== true) throw new Error("Keyboard input was not confirmed. Check focus before retrying.");
    return finish({ sent: true, window: f.window.id, focusId: f.focusId,
      ...(action === "type" && (result.typeMethod === "replaceSelection" || result.typeMethod === "sendInput") && { typeMethod: result.typeMethod }),
      ...(inlinePng && { cursor: result.cursor, systemCursor: result.cursor }) }, result.waitFor);
  }
  if (action === "tabs" || action === "dom") {
    if (action === "dom" && !args.tab) throw new Error("Select a tab ID from tabs");
    const port = Number(process.env.PI_COMPUTER_CDP_PORT ?? 9222);
    if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error("Invalid PI_COMPUTER_CDP_PORT");
    return { data: decode(await target.invoke({ action, tab: args.tab, port }, signal)) };
  }
  const d = await desktop(target, action === "windows" || args.window !== undefined || shot?.window ? "windows" : "status", signal);
  d.systemCursor = d.cursor;
  const { screen, win, point, capture } = geometry(d, args);
  if (action === "status" || action === "windows") return { data: { ...d, screen } };
  const guard = win ? { guard: win } : {};
  if (action === "inspect") {
    if (!d.uia) throw new Error("UI Automation requires an interactive Windows desktop");
    if (!win) throw new Error("Select a visible window ID from windows");
    return { data: decode(await target.invoke({ action, ...guard, lease: session.lease }, signal)) };
  }
  if (action === "uia") {
    if (!win || !d.uia || !d.uiaActions) throw new Error("UI Automation input unavailable. Inspect a visible window first.");
    checkCapture(d);
    await beforeInput?.(d);
    signal.throwIfAborted();
    const { element, operation } = args;
    const result = await sendInput({ action, ...guard, element, operation });
    if (result?.sent !== true) throw new Error("UIA operation not confirmed. Inspect before retrying.");
    return finish({ sent: true, window: win.id, element, operation }, result.waitFor);
  }
  if (action === "screenshot") {
    if (!d.capture) throw new Error("Capture unavailable. " + d.notes.join(" "));
    const area = capture();
    const png = await target.invoke({ action, ...area, ...guard, lease: session.lease }, signal);
    validatePng(png, area);
    return { data: { area, cursor: d.cursor, systemCursor: d.systemCursor, mapping }, png };
  }
  if (!inputActions.has(action)) throw new Error("Unknown computer action");
  checkCapture(d);
  const monitors = d.monitors.map(({ x, y, width, height }) => ({ x, y, width, height }));
  const plan = action === "sequence" ? planSequence(args, d, !!beforeInput) : undefined;
  const steps = plan?.steps;
  if (!steps && !d.mouse) throw new Error("Mouse control unavailable. " + d.notes.join(" "));
  const start = steps ? undefined : point();
  const command = steps ? { action, steps } : pointerCommand(args, d.cursor, start, !!beforeInput);
  await beforeInput?.(d);
  signal.throwIfAborted();
  const result = await sendInput({ ...command, ...guard, monitors }).catch(error => {
    if (plan && error instanceof Error) {
      const match = /^Step (\d+):/.exec(error.message);
      const source = match && plan.source[Number(match[1]) - 1];
      if (source) throw new Error(error.message.replace(match![0], `Step ${source}:`));
    }
    throw error;
  });
  if (steps && result?.completed !== steps.length) throw new Error("Sequence incomplete. Observe the desktop before retrying.");
  if (!Number.isSafeInteger(result?.cursor?.x) || !Number.isSafeInteger(result?.cursor?.y)) throw new Error("Cannot verify system cursor position");
  return finish({ ...start, ...(steps && { completed: args.steps!.length }), cursor: result.cursor, systemCursor: result.cursor }, result.waitFor);
}
