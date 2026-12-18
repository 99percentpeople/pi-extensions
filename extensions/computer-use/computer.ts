import { setTimeout as delay } from "node:timers/promises";
import { StringEnum } from "@earendil-works/pi-ai";
import { Type, type Static } from "typebox";
import { checkBrowserTarget, isBrowserRead } from "./browser.ts";
import { geometry, isRect, type Desktop, type DesktopWindow } from "./coordinates.ts";
import { chord, literal, textChunks } from "./keyboard.ts";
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
  trajectory: Type.Optional(choices(["straight", "curve"], "Path of smooth movement. Prefer curve for ordinary travel, straight (default) for precision. Sequence defaults do not bend held strokes; set curve on a drag or held move explicitly.")),
  easing: Type.Optional(choices(["linear", "easeInOut"], "Speed profile along the path. Default easeInOut.")),
  holdMs: Type.Optional(Type.Integer({ minimum: 0, maximum: 5000, description: "Time to hold each click before releasing, in ms." })),
  button: Type.Optional(choices(["left", "right", "middle"], "Default left. mouseup inherits the held button.")),
  count: Type.Optional(Type.Integer({ minimum: 1, maximum: 2, description: "Click count. Use 2 for double-click." })),
  delta: Type.Optional(Type.Integer({ minimum: -50, maximum: 50, description: "Scroll steps. Positive down, negative up." })),
};
const keyboard = {
  focusId: Type.Optional(Type.String({ minLength: 1, maxLength: 512, description: "Optional exact keyboard lock from focus or the latest focusId after input. Omit to follow the current field in a specified window. Do not reuse across focus changes." })),
  text: Type.Optional(Type.String({ minLength: 1, maxLength: 1024, description: "Literal text for type. LF/CRLF may send Enter and submit a form or command. Use only in a verified multiline editor. Use key for Tab." })),
  typeDelayMs: Type.Optional(Type.Integer({ minimum: 0, maximum: 1000, description: "Requested spacing in ms between Unicode characters for type. Omit for native speed." })),
  key: Type.Optional(Type.String({ minLength: 1, maxLength: 64, description: "One key or combination, e.g. Enter, Shift+Tab, Ctrl+A, Cmd+Left." })),
};
const step = Type.Object({
  action: choices(["drag", "mousedown", "move", "mouseup", "click", "doubleclick", "scroll", "wait", "key", "type"],
    "drag requires x,y,toX,toY. move requires x,y. mousedown, click, doubleclick and scroll may omit both for the current pointer. Pair each mousedown with mouseup. wait needs ms."),
  window: Type.Optional(Type.String({ minLength: 1, description: "Override the sequence window for a pointer or keyboard step. A held drag keeps its starting window." })),
  monitor: Type.Optional(Type.String({ minLength: 1, description: "Override monitor.* for this step, including both ends of a drag." })),
  toX: coord, toY: coord,
  ...pointer, ...keyboard,
  method: Type.Optional(choices(["paste"], "Type step only: temporarily paste supplied text. Requires paste permission. Omit typeDelayMs.")),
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
  role: Type.Optional(Type.String({ minLength: 1, maxLength: 80 })),
  enabled: Type.Optional(Type.Boolean()), selected: Type.Optional(Type.Boolean()),
  toggle: Type.Optional(choices(["On", "Off", "Indeterminate"], "Expected TogglePattern state.")),
}, { additionalProperties: false, description: "find: exact name, automationId or role (browser: searchbox, textbox, link, button, text or tag; max 20 results). State filters are native only. Windows waits require name or automationId." }));
export const parameters = Type.Object({
  action: choices(["status", "start", "stop", "windows", "focus", "screenshot", "move", "click", "doubleclick", "sequence", "scroll", "wait", "waitUntil", "type", "key", "inspect", "uia", "window", "clipboard", "find", "control", "browser"],
    "start opens a session, stop ends it. sequence runs ordered input steps on the target. focus reads the keyboard target. browser handles Chromium tabs, targeted queries and dom: elements; control is native only."),
  steps: Type.Optional(Type.Array(step, { minItems: 1, maxItems: 128, description: "For sequence only, up to 128 steps and 18 seconds estimated input. x, y, toX and toY accept expressions such as window.x + 20 or screen.centerY. Set window ID for window.*. Use drag for straight strokes; mousedown, moves and mouseup for paths." })),
  scope: Type.Optional(choices(["monitor", "all", "region", "window"], "Screenshot scope. Defaults to primary monitor, or infers region/window from fields.")),
  monitor: Type.Optional(Type.String({ minLength: 1, description: "Monitor ID from status, for capture or monitor variables." })),
  window: Type.Optional(Type.String({ minLength: 1, description: "Observed window ID. Guards pointer hits, binds window.* and sets the sequence default. Keyboard input may activate this window if permitted." })),
  ...pointer, ...keyboard, width: coord, height: coord, ms: waitMs,
  text: Type.Optional(Type.String({ minLength: 1, maxLength: 16384, description: "Standalone type (LF may submit), clipboard write, or browser type. Never send secrets." })),
  method: Type.Optional(choices(["auto", "keyboard", "native", "paste"], "Standalone type. Auto never uses the clipboard; paste requires that feature. Native refuses keyboard fallback.")),
  verifyText: Type.Optional(Type.Boolean({ description: "Require exact target-side verification where supported. Does not return field contents." })),
  element: Type.Optional(Type.String({ pattern: "^(uia|ax|atspi|dom):[a-f0-9]{24}$", description: "uia:/ax:/atspi: from inspect/find → control. dom: from browser find → browser with window, tab and a listed operation." })),
  operation: Type.Optional(choices(["invoke", "toggle", "select", "expand", "collapse", "tabs", "find", "click", "focus", "type", "activate", "minimize", "maximize", "restore", "move", "resize", "close", "read", "write", "status", "clear", "copy", "paste"], "browser: tabs; find (tab, control filter); click/focus/type (foreground window, tab, dom: element; type also needs text). control/uia: listed native operations only. window: activate/minimize/maximize/restore/move (x,y)/resize (width,height)/close. clipboard: status (formats only), read, write, clear, copy selection or paste existing contents. Copy/paste require window or focusId.")),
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
  tab: Type.Optional(Type.String({ minLength: 1, maxLength: 128, description: "Page ID from browser operation tabs. Required for all other browser operations. Not a desktop window ID." })),
  path: Type.Optional(Type.String({ minLength: 1, description: "Optional new .png file in the active workspace." })),
}, { additionalProperties: false });

export type Args = Static<typeof parameters>;
const inputActions = new Set(["move", "click", "doubleclick", "sequence", "scroll", "type", "key", "uia", "control", "window", "browser"]);
export const isInput = (args: Args) => inputActions.has(args.action) && !isBrowserRead(args);

// Dispatch and post-input focus are separate facts: a dialog may now own
// focus. An inconclusive sample cannot undo input or justify repeating it.
function observedFocus(raw: unknown) {
  const hint = raw as { focusId?: unknown; window?: unknown; role?: unknown } | null;
  if (typeof hint?.focusId !== "string" || !hint.focusId || hint.focusId.length > 512 || /[\x00-\x1f\x7f-\x9f]/.test(hint.focusId)
    || typeof hint.window !== "string" || !/^(?:0x[0-9a-f]+|\d{1,20})$/i.test(hint.window)) return { focusStatus: "unavailable" };
  const { focusId, window: focusWindow, role } = hint;
  return { focusId, focusWindow, ...(typeof role === "string" && /^[a-zA-Z.]{1,70}$/.test(role) && { focusRole: role }) };
}

function decode(data: Buffer) {
  try {
    return JSON.parse(data.toString("utf8"));
  } catch {
    throw new Error("Invalid desktop helper response");
  }
}

export async function desktop(target: Target, action: "status" | "windows" | "focus", signal: AbortSignal): Promise<Desktop> {
  return desktopResult(target, action, await target.invoke({ action }, signal));
}

function desktopResult(target: Target, action: "status" | "windows" | "focus", data: Buffer): Desktop {
  const raw = decode(data);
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
  if (d.controls && !["uia", "ax", "atspi"].includes(d.controls)) throw new Error("Invalid control provider");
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
  session: { readonly lease?: string; readonly windowManagement?: boolean } = {},
): Promise<Result> {
  const { action } = args;
  checkBrowserTarget(args);
  if (action === "sequence") {
    const window = sequenceWindow(args);
    if (window !== args.window) args = { ...args, window };
  }
  const shot: Args | undefined = args.captureAfter ? {
    ...(args.captureAfter === true ? { window: action === "window" ? undefined : args.window, monitor: args.monitor } : args.captureAfter), action: "screenshot",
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
  const only = (...fields: string[]) => {
    if (Object.keys(args).some(k => k !== "action" && !fields.includes(k))) {
      if (isBrowserRead(args)) throw new Error(`Unexpected browser field. For ${args.operation} use only action, ${fields.join(", ")}.`);
      throw new Error(`Unexpected ${action} field`);
    }
  };
  if (args.method !== undefined && action !== "type") throw new Error("method requires standalone type");
  if (args.verifyText !== undefined && action !== "type" && !(action === "browser" && args.operation === "type")) throw new Error("verifyText requires type");
  const port = Number(process.env.PI_COMPUTER_CDP_PORT ?? 9222);
  if (action === "browser" && (!Number.isInteger(port) || port < 1 || port > 65535)) throw new Error("Invalid PI_COMPUTER_CDP_PORT");
  const clipboardKey = action === "clipboard" && (args.operation === "copy" || args.operation === "paste");
  if (action === "clipboard" && !clipboardKey) {
    only("operation", "text");
    const { operation, text } = args;
    if (operation !== "read" && operation !== "write" && operation !== "status" && operation !== "clear") throw new Error("Unknown clipboard operation");
    if (operation === "write" ? !text || text.length > 16384 || /[\0\uD800-\uDFFF]/u.test(text) : text !== undefined) throw new Error("Use plain text only for clipboard write");
    const d = await desktop(target, "status", signal);
    if (operation === "write" || operation === "clear") await beforeInput?.(d);
    signal.throwIfAborted();
    const result = decode(await target.invoke({ action, operation, text, lease: session.lease }, signal));
    if (operation === "status" && [result?.empty, result?.hasText, result?.hasImage, result?.hasFiles].every(v => typeof v === "boolean")) {
      return { data: { empty: result.empty, hasText: result.hasText, hasImage: result.hasImage, hasFiles: result.hasFiles } };
    }
    if (operation === "clear" && result?.cleared === true) return { data: { cleared: true } };
    if (operation === "read" && typeof result?.text === "string" && result.text.length <= 16384) return { data: { text: result.text } };
    if (operation === "write" && result?.written === true) return { data: { written: true, sessionOnly: result.sessionOnly === true } };
    throw new Error("Clipboard result not confirmed. Check before retrying.");
  }
  if (action === "find" || (action === "browser" && args.operation === "find")) {
    const browser = action === "browser";
    if (browser) only("operation", "tab", "control");
    else only("window", "control");
    const filter = args.control;
    if ((!browser && !args.window) || !filter || !Object.keys(filter).length || Object.values(filter).some(v => v === undefined)) {
      throw new Error(`${browser ? "browser find requires tab" : "find requires window"} and a nonempty control filter`);
    }
    if (browser) {
      if (Object.entries(filter).some(([k, v]) => !["name", "automationId", "role"].includes(k) || typeof v !== "string" || !v.trim())) {
        throw new Error("Browser find requires name, automationId or role; state filters are native only");
      }
      const data = decode(await target.invoke({ action: "browserFind", tab: args.tab, port, control: filter }, signal));
      if (!Array.isArray(data?.elements) || data.elements.length > 20 || Buffer.byteLength(JSON.stringify(data.elements)) > 8192) {
        throw new Error("Invalid browser find result");
      }
      return { data: { elements: data.elements, truncated: !!data.truncated, scanIncomplete: !!data.scanIncomplete, resultsLimited: !!data.resultsLimited } };
    }
  }
  // Read-only PI1 queries stay separate from desktop-gated browser input.
  if (action === "browser" && args.operation === "tabs") {
    only("operation");
    return { data: decode(await target.invoke({ action: "tabs", port }, signal)) };
  }
  const resultFields = ["waitFor", "captureAfter", "settleMs", "path", "verifyChange", "diffOnly", ...Object.keys(changeThresholds), "verifyRegions", "tolerance"];
  if (clipboardKey) {
    only("operation", "window", "focusId", ...resultFields);
    if (!args.window && !args.focusId) throw new Error("Clipboard copy and paste require window or focusId");
  } else if (action === "window") {
    const move = args.operation === "move", resize = args.operation === "resize";
    only("operation", "window", ...resultFields, ...(move ? ["x", "y", "monitor"] : resize ? ["width", "height", "monitor"] : []));
    if (!args.window || !["activate", "minimize", "maximize", "restore", "move", "resize", "close"].includes(args.operation ?? "")) throw new Error("Specify window ID and operation");
  } else if (action === "browser") {
    only("tab", "window", "element", "operation", ...resultFields, ...(args.operation === "type" ? ["text", "verifyText"] : []));
  } else if (action === "uia" || action === "control") {
    if (action === "uia" && (!target.windowsEvents || !args.window || !/^\d{1,20}$/.test(args.window))) throw new Error("uia requires a Windows window ID");
    if (!args.window || !args.element || !/^(uia|ax|atspi):[a-f0-9]{24}$/.test(args.element) || !["invoke", "toggle", "select", "expand", "collapse"].includes(args.operation ?? "")) {
      throw new Error("Use an element and supported operation from inspect");
    }
    only("window", "element", "operation", ...resultFields);
  } else if (args.element !== undefined || args.operation !== undefined) throw new Error("element and operation require uia, control or browser");
  const eventWait = args.waitFor === undefined ? undefined : inputWait(args.waitFor, args.window);
  const input = isInput(args) || clipboardKey;
  if (eventWait && !input) throw new Error("waitFor requires input");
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
  if ([args.condition, args.timeoutMs, args.intervalMs, args.stableMs, args.title, action === "find" ? undefined : args.control].some(v => v !== undefined)) {
    throw new Error("Condition options require waitUntil");
  }
  if (args.verifyChange && (!input || !shot)) throw new Error("verifyChange requires input and captureAfter");
  if (!args.verifyChange && (args.diffOnly || args.verifyRegions !== undefined || args.minChangedPixels !== undefined ||
      args.minChangedWidth !== undefined || args.minChangedHeight !== undefined || args.tolerance !== undefined)) {
    throw new Error("Comparison options require verifyChange or a visual wait");
  }
  if (args.diffOnly && args.path) throw new Error("diffOnly cannot guarantee a PNG; omit path");
  const canCapture = input || action === "wait";
  if ((args.captureAfter !== undefined || args.settleMs !== undefined) && !canCapture) throw new Error("Use captureAfter and settleMs only with input or wait");
  if (args.path && ((action !== "screenshot" && !args.captureAfter) || !/\.png$/i.test(args.path))) throw new Error("Use path only for PNG screenshots");
  if (args.ms !== undefined && action !== "wait") throw new Error("Use ms only for wait");
  if (args.settleMs !== undefined && (!Number.isInteger(args.settleMs) || args.settleMs < 0 || args.settleMs > 5000)) throw new Error("Invalid settleMs");
  if (args.holdMs !== undefined && action !== "click" && action !== "doubleclick") throw new Error("Use holdMs only for clicks");
  if ((args.durationMs !== undefined || args.moveSteps !== undefined || args.easing !== undefined || args.trajectory !== undefined) &&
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
  async function finish(data: object, reply?: { waitFor?: unknown; focusAfter?: unknown }): Promise<Result> {
    if (eventWait) data = { ...data, waitFor: { ...eventResult(reply?.waitFor, eventWait), event: args.waitFor!.event } };
    if (reply?.focusAfter !== undefined) data = { ...data, ...observedFocus(reply.focusAfter) };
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
  const keyboard = action === "type" || action === "key" || clipboardKey;
  if ((args.key !== undefined && action !== "key") || (args.text !== undefined && action !== "type" && action !== "browser")
    || (args.focusId !== undefined && !keyboard)) throw new Error("Use text for type, key for a shortcut and focusId only for keyboard input");
  if (action === "wait") {
    if (args.ms === undefined || !Number.isInteger(args.ms) || args.ms < 0 || args.ms > 5000) throw new Error("wait needs ms between 0 and 5000");
    await delay(args.ms, undefined, { signal });
    return finish({ waitedMs: args.ms });
  }
  if (action === "focus" || keyboard) {
    const text = action === "type" ? literal(args.text, 16384) : undefined;
    const method = args.method ?? "auto";
    if (!["auto", "native", "keyboard", "paste"].includes(method) || ((method === "native" || method === "paste") && args.typeDelayMs)) throw new Error("Invalid type method or incompatible delay");
    const key = action === "key" ? chord(args.key) : undefined;
    const requireNative = method === "native" || args.verifyText;
    if (requireNative && (args.typeDelayMs || method === "keyboard" || method === "paste")) throw new Error("Native insertion or verification is unavailable for this request");
    const preferNative = method === "auto" && text && text.length > 1024 && !args.typeDelayMs;
    const planKeys = (value: string) => {
      const chunks = textChunks(value, args.typeDelayMs);
      if (chunks.length > 1 && (args.waitFor || args.verifyChange)) throw new Error("Multi-part input cannot combine waitFor or verifyChange; use native or paste instead");
      return chunks.map(part => ({ action, ...part, ...(method === "keyboard" && { keyboardOnly: true }) }));
    };
    const keys = text && method !== "paste" && !requireNative && !preferNative ? planKeys(text) : undefined;
    // Only explicit keyboard requests may change foreground. Observe the
    // exact receiver once, then pin all parts to it; never reactivate on drift.
    let guard: DesktopWindow | undefined;
    let d: Desktop;
    if (keyboard && args.window !== undefined) {
      const list = await desktop(target, "windows", signal);
      guard = geometry(list, { window: args.window }).win!;
      if (!list.keyboard || !list.focusAvailable) throw new Error("Keyboard or focus unavailable. " + list.notes.join(" "));
      if (requireNative && !list.nativeText) throw new Error("Native insertion or verification is unavailable for this request");
      checkCapture(list);
      await beforeInput?.(list);
      signal.throwIfAborted();
      d = desktopResult(target, "focus", await target.invoke({ action: "prepareKeyboard", guard,
        lease: session.lease, autoActivate: session.windowManagement === true }, signal));
    } else {
      d = await desktop(target, "focus", signal);
    }
    const f = d.focused;
    if (!d.focusAvailable || !f?.focusId || !f.window?.id || !isRect(f.window)) {
      throw new Error("No keyboard focus detected. " + d.notes.join(" "));
    }
    const owned = d.windowsSessionId && f.window.owner === args.window && f.window.title === "" && f.window.pid
      && (!guard || f.window.pid === guard.pid);
    if ((args.window !== undefined && args.window !== f.window.id && !owned)
      || (args.focusId !== undefined && args.focusId !== f.focusId)) throw new Error("Focus changed. Check the last action's focusWindow and focusId or run focus again. A new dialog needs its own window ID.");
    if (action === "focus") return { data: f };
    if (!d.keyboard) throw new Error("Keyboard input unavailable. " + d.notes.join(" "));
    if ((action === "type" || clipboardKey) && f.element?.password) throw new Error("Cannot type into a protected field or copy from it");
    if (clipboardKey) {
      if (!guard) {
        checkCapture(shot?.window && shot.window !== f.window.id ? await desktop(target, "windows", signal) : d);
        await beforeInput?.(d);
      }
      signal.throwIfAborted();
      const operation = args.operation;
      const result = await sendInput({ action, operation: operation === "copy" ? "copy" : "pasteCurrent", focusId: f.focusId });
      if (result?.sent !== true) throw new Error("Clipboard shortcut not confirmed. Observe before retrying.");
      return finish({ sent: true, operation, window: f.window.id, focusId: f.focusId,
        ...(operation === "copy" && { clipboardChanged: result.clipboardChanged === true }) }, result);
    }
    const direct = requireNative || (preferNative && f.nativeInsert === true);
    if (requireNative && d.windowsSessionId && f.nativeInsert === false) {
      throw new Error("Windows native insertion and verifyText require a supported multiline editor. No text sent. For single-line fields use auto without verifyText and inspect the result.");
    }
    if (direct && !d.nativeText) throw new Error("Native insertion or verification is unavailable for this request");
    const parts = !text ? [{ action, chord: key }] : method === "paste" ? [{ action: "clipboard", operation: "paste", text }]
      : direct ? [{ action: "insert", text, verifyText: args.verifyText }] : keys ?? planKeys(text);
    if (!guard) {
      checkCapture(shot?.window && shot.window !== f.window.id ? await desktop(target, "windows", signal) : d);
      await beforeInput?.(d);
    }
    const commandHandoff = guard && d.windowsSessionId && !args.focusId && parts.length === 1 && parts[0].action === "type" && !text?.includes("\n");
    let result;
    for (const [i, part] of parts.entries()) {
      signal.throwIfAborted();
      const command = { ...part, focusId: f.focusId, ...(commandHandoff && { guard, commandHandoff: true }) };
      try {
        result = i + 1 === parts.length ? await sendInput(command) : decode(await target.invoke({ ...command, lease: session.lease }, signal));
        if (result?.sent !== true || (args.verifyText && !result.verified)) throw new Error("Keyboard input was not confirmed. Check focus before retrying.");
      } catch (error) {
        if (!i) throw error;
        throw new Error(`Part ${i + 1} failed after partial input. Observe before retrying: ${error instanceof Error ? error.message : error}`);
      }
    }
    const handedOff = commandHandoff && typeof result.handoff?.focusId === "string" && typeof result.handoff.window === "string";
    return finish({ sent: true, window: handedOff ? result.handoff.window : f.window.id,
      ...(action === "key" ? { inputFocusId: f.focusId } : { focusId: handedOff ? result.handoff.focusId : f.focusId }),
      ...(parts.length > 1 && { parts: parts.length }), ...(args.verifyText && { verified: true }),
      ...(action === "type" && ["replaceSelection", "insertText", "sendInput", "keyboard", "paste"].includes(result.typeMethod) && { typeMethod: result.typeMethod }),
      ...(inlinePng && { cursor: result.cursor, systemCursor: result.cursor }) }, result);
  }
  const hasTargets = args.window !== undefined || args.steps?.some(s => s.window !== undefined);
  const d = await desktop(target, action === "windows" || hasTargets || shot?.window ? "windows" : "status", signal);
  d.systemCursor = d.cursor;
  const canRestore = action === "window" && (args.operation === "restore" || args.operation === "activate");
  const { screen, win, point, capture, dimension } = geometry(canRestore ? { ...d, windows: [...(d.windows ?? []), ...(d.minimized ?? [])] } : d, args);
  if (action === "status" || action === "windows") return { data: { ...d, screen } };
  const guard = win ? { guard: win } : {};
  if (action === "inspect" || action === "find") {
    if (!d.uia && !d.controls) throw new Error("Accessibility inspection unavailable on this desktop");
    if (!win) throw new Error("Select a visible window ID from windows");
    const data = decode(await target.invoke({ action: "inspect", ...guard, control: args.control, lease: session.lease }, signal));
    if (action === "inspect") return { data };
    if (!Array.isArray(data?.elements)) throw new Error("Invalid control search result");
    const entries = Object.entries(args.control!);
    const matches = data.elements.filter((item: Record<string, unknown>) => entries.every(([k, v]) => item[k] === v));
    const resultsLimited = !!data.resultsLimited || matches.length > 20;
    const scanIncomplete = data.scanIncomplete ?? !!data.truncated;
    return { data: { elements: matches.slice(0, 20), truncated: resultsLimited || scanIncomplete, resultsLimited, scanIncomplete } };
  }
  if (action === "window" || action === "browser") {
    if (!win) throw new Error("Select a window first");
    const { operation, tab, element } = args;
    let fields = {};
    if (action === "browser") fields = { port, tab, element, ...(operation === "type" && { text: literal(args.text, 16384), verifyText: args.verifyText }) };
    if (operation === "move") fields = point();
    if (operation === "resize") {
      const width = dimension(args.width, "width"), height = dimension(args.height, "height");
      if (width < 1 || height < 1 || width > 32767 || height > 32767) throw new Error("Invalid window size");
      fields = { width, height };
    }
    checkCapture(d);
    await beforeInput?.(d);
    signal.throwIfAborted();
    const result = await sendInput({ action, ...guard, operation, ...fields });
    if (target.windowsEvents && action === "window" && operation === "activate") {
      if (result?.foreground !== true || typeof result.sent !== "boolean") throw new Error("Foreground not confirmed. Check focus and windows before continuing.");
      return finish({ sent: result.sent, foreground: true, window: win.id, operation }, result);
    }
    if (result?.sent !== true || (args.verifyText && result.verified !== true)) throw new Error("Operation not confirmed. Observe before retrying.");
    return finish({ sent: true, window: win.id, operation, ...(args.verifyText && { verified: true }) }, result);
  }
  if (action === "uia" || action === "control") {
    if (!win || !(d.uia && d.uiaActions || d.controls && d.controls !== "uia")) throw new Error("UI Automation input unavailable. Inspect a visible window first.");
    if (!args.element?.startsWith(`${d.controls ?? "uia"}:`)) throw new Error("Wrong element provider. Inspect again.");
    checkCapture(d);
    await beforeInput?.(d);
    signal.throwIfAborted();
    const { element, operation } = args;
    const result = await sendInput({ action: "uia", ...guard, element, operation });
    if (result?.sent !== true) throw new Error("UIA operation not confirmed. Inspect before retrying.");
    return finish({ sent: true, window: win.id, element, operation }, result);
  }
  if (action === "screenshot") {
    if (!d.capture) throw new Error("Capture unavailable. " + d.notes.join(" "));
    const area = capture();
    const png = await target.invoke({ action, ...area, ...guard, lease: session.lease }, signal);
    validatePng(png, area);
    return { data: { area, cursor: d.cursor, systemCursor: d.systemCursor, mapping }, png };
  }
  if (!isInput(args)) throw new Error("Unknown computer action");
  checkCapture(d);
  const monitors = d.monitors.map(({ x, y, width, height }) => ({ x, y, width, height }));
  const plan = action === "sequence" ? planSequence(args, d, !!beforeInput) : undefined;
  const steps = plan?.steps;
  if (!steps && !d.mouse) throw new Error("Mouse control unavailable. " + d.notes.join(" "));
  const start = steps ? undefined : point();
  const command = plan ? { action, steps, stepGuards: plan.stepGuards,
    autoActivate: !!hasTargets && session.windowManagement === true && plan.steps.some(s => s.action === "key" || s.action === "type" || s.action === "paste") }
    : pointerCommand(args, d.cursor, start, !!beforeInput);
  await beforeInput?.(d);
  signal.throwIfAborted();
  const result = await sendInput({ ...command, ...guard, monitors }).catch(error => {
    if (plan && error instanceof Error) {
      const match = /^Step (\d+):/.exec(error.message);
      const source = match && plan.source[Number(match[1]) - 1];
      if (source) {
        const message = error.message.replace(match![0], `Step ${source}:`);
        if (message.includes(": preflight failed before any input:")) throw new Error(message);
        const partial = message.includes("No text sent.") ? "" : " The failed step may have partially executed.";
        throw new Error(`${message} Completed ${source - 1}/${args.steps!.length} steps before this step.${partial} Observe before continuing; do not replay.`);
      }
    }
    throw error;
  });
  if (steps && result?.completed !== steps.length) throw new Error("Sequence incomplete. Observe the desktop before retrying.");
  if (!Number.isSafeInteger(result?.cursor?.x) || !Number.isSafeInteger(result?.cursor?.y)) throw new Error("Cannot verify system cursor position");
  return finish({ ...start, ...(steps && { completed: args.steps!.length }), cursor: result.cursor, systemCursor: result.cursor }, result);
}
