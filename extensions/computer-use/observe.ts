import { setTimeout as delay } from "node:timers/promises";
import { read as decodePng, write as encodePng } from "pngjs/lib/png-sync.js";
import type { Args } from "./computer.ts";
import type { Desktop, Rect } from "./coordinates.ts";

export interface Result { data: object; png?: Buffer }
interface Frame { area: Rect; pixels: Buffer }
interface Observation {
  nativeWait?(request: EventWait): Promise<Result>;
  capture(signal: AbortSignal): Promise<Result>;
  probe(action: "windows" | "focus", signal: AbortSignal): Promise<Desktop>;
}

function bounded(value: number, min: number, max: number, name: string) {
  if (!Number.isInteger(value) || value < min || value > max) throw new Error(`${name} must be ${min}–${max}`);
  return value;
}

type Thresholds = Pick<Args, "minChangedPixels" | "minChangedWidth" | "minChangedHeight">;
function checkThresholds(area: Rect, thresholds: Thresholds) {
  bounded(thresholds.minChangedPixels ?? 1, 1, area.width * area.height, "minChangedPixels");
  bounded(thresholds.minChangedWidth ?? 1, 1, area.width, "minChangedWidth");
  bounded(thresholds.minChangedHeight ?? 1, 1, area.height, "minChangedHeight");
}

export function checkComparison(area: Rect, args: Args) {
  // Decoding holds two RGBA frames plus scratch storage. Prefer small crops.
  const size = area.width * area.height;
  if (size > 9_000_000) throw new Error("Pixel comparison is limited to 9 MP. Use a smaller captureAfter region.");
  checkThresholds(area, args);
  if (args.verifyRegions !== undefined) {
    if (!Array.isArray(args.verifyRegions) || !args.verifyRegions.length || args.verifyRegions.length > 16) throw new Error("Use 1–16 verifyRegions");
    let budget = 9_000_000;
    for (const region of args.verifyRegions) {
      if (!region || ![region.x, region.y, region.width, region.height].every(Number.isSafeInteger) || region.width < 1 || region.height < 1 ||
          region.x < area.x || region.y < area.y || region.x + region.width > area.x + area.width || region.y + region.height > area.y + area.height) {
        throw new Error("Each verifyRegions rectangle must be inside captureAfter");
      }
      checkThresholds(region, region);
      budget -= region.width * region.height;
      if (budget < 0) throw new Error("Combined verifyRegions exceed 9 MP");
    }
  }
  bounded(args.tolerance ?? 0, 0, 254, "tolerance");
}

export function frame(result: Result, args: Args): Frame {
  const { area } = result.data as { area: Rect };
  checkComparison(area, args);
  const png = result.png!;
  // The screenshot path already verified the signature and expected geometry.
  // Avoid the decoder's unbounded inflate path for interlaced input.
  if (png.length < 33 || png.toString("ascii", 12, 16) !== "IHDR" || png[28] !== 0) {
    throw new Error("Pixel comparison requires a non-interlaced PNG");
  }
  const { data, width, height } = decodePng(png);
  if (width !== area.width || height !== area.height || data.length !== width * height * 4) {
    throw new Error("Unexpected pixel dimensions");
  }
  return { area, pixels: data };
}

// Compare decoded RGB, not file bytes: ancillary chunks, palettes and PNG
// compression can vary even when every visible pixel is identical.
function compare(before: Frame, after: Frame, args: Args) {
  const { x, y, width, height } = before.area;
  const area = after.area;
  if (x !== area.x || y !== area.y || width !== area.width || height !== area.height) {
    throw new Error("Capture area moved or resized; use a fixed region for comparison");
  }
  const a = before.pixels, b = after.pixels, tolerance = args.tolerance ?? 0;
  function measure(rect: Rect, limits: Thresholds) {
    let count = 0, left = rect.width, top = rect.height, right = -1, bottom = -1;
    for (let row = 0; row < rect.height; row++) {
      let i = ((rect.y - y + row) * width + rect.x - x) * 4;
      for (let col = 0; col < rect.width; col++, i += 4) {
        if (Math.abs(a[i] - b[i]) <= tolerance && Math.abs(a[i + 1] - b[i + 1]) <= tolerance
          && Math.abs(a[i + 2] - b[i + 2]) <= tolerance) continue;
        left = Math.min(left, col);
        right = Math.max(right, col);
        top = Math.min(top, row);
        bottom = row;
        count++;
      }
    }
    const changeBounds = count ? { x: rect.x + left, y: rect.y + top, width: right - left + 1, height: bottom - top + 1 } : null;
    const changed = count >= (limits.minChangedPixels ?? 1) && right - left + 1 >= (limits.minChangedWidth ?? 1)
      && bottom - top + 1 >= (limits.minChangedHeight ?? 1);
    return { changed, changedPixels: count, changeBounds };
  }
  const full = measure(area, args);
  if (!args.verifyRegions) return full;
  const regions = args.verifyRegions.map((rect, index) => ({ index, ...measure(rect, rect) }));
  return { ...full, regions, changed: full.changed && regions.every(r => r.changed) };
}

export function verified(before: Frame, result: Result, args: Args): Result {
  const after = frame(result, args);
  const diff = compare(before, after, args);
  const data = { ...result.data, ...diff };
  if (!args.diffOnly) return { data, png: result.png };
  const area = diff.changeBounds;
  if (!area) return { data: { ...data, imageOmitted: true } };
  const crop = { width: area.width, height: area.height, data: Buffer.alloc(area.width * area.height * 4) };
  for (let row = 0; row < area.height; row++) {
    const offset = ((area.y - after.area.y + row) * after.area.width + area.x - after.area.x) * 4;
    after.pixels.copy(crop.data, row * area.width * 4, offset, offset + area.width * 4);
  }
  return { data: { ...data, comparedArea: after.area, area }, png: encodePng(crop) };
}

// Match the canonical roles returned by windows/focus.rs. A typo must not
// turn a controlGone wait into a successful absence check.
const uiaRoles = new Set(("Button Calendar CheckBox ComboBox Edit Hyperlink Image ListItem List Menu MenuBar MenuItem " +
  "ProgressBar RadioButton ScrollBar Slider Spinner StatusBar Tab TabItem Text ToolBar ToolTip Tree TreeItem " +
  "Custom Group Thumb DataGrid DataItem Document SplitButton Window Pane Header HeaderItem Table TitleBar " +
  "Separator SemanticZoom AppBar").split(" "));

export function uiaSelector(control: NonNullable<Args["control"]>) {
  if (control.role === undefined) return control;
  if (typeof control.role !== "string") throw new Error("Invalid UIA role");
  const short = control.role.replace(/^ControlType\./, "");
  if (!uiaRoles.has(short)) throw new Error("Invalid UIA role. Use the role from inspect, e.g. ControlType.Button or Button.");
  return { ...control, role: `ControlType.${short}` };
}

// A provider can expose only the currently realized portion of a collection.
// Request this evidence for item or unqualified searches. This flag is an
// internal scan option, not a property to match against a returned control.
export function uiaQuery(control: NonNullable<Args["control"]>) {
  const item = !control.role || ["ControlType.ListItem", "ControlType.TreeItem", "ControlType.DataItem"].includes(control.role);
  return item ? { ...control, checkCollections: true } : control;
}

export function nativeWaitSpec(wait?: EventWait) {
  return wait?.control ? { ...wait, control: uiaQuery(wait.control) } : wait;
}

type ControlCondition = "controlAppeared" | "controlGone" | "controlState";
function isControl(condition: unknown): condition is ControlCondition {
  return condition === "controlAppeared" || condition === "controlGone" || condition === "controlState";
}
function controlWait(condition: ControlCondition, window: string | undefined, control: Args["control"], timeoutMs: number, intervalMs: number): EventWait {
  if (!window || !/^\d{1,20}$/.test(window)) throw new Error("Control waits require a Windows window ID");
  if (!control || (!control.name && !control.automationId)) throw new Error("Specify an exact control name or automationId");
  const { name, automationId, role, enabled, selected, toggle } = control;
  if (Object.keys(control).some(k => !["name", "automationId", "role", "enabled", "selected", "toggle"].includes(k)) ||
      [name, automationId].some(s => s !== undefined && (typeof s !== "string" || !s.trim() || s.length > 160)) ||
      (role !== undefined && typeof role !== "string") ||
      [enabled, selected].some(b => b !== undefined && typeof b !== "boolean") ||
      (toggle !== undefined && !["On", "Off", "Indeterminate"].includes(toggle))) throw new Error("Invalid UIA control selector");
  const state = enabled !== undefined || selected !== undefined || toggle !== undefined;
  if (state !== (condition === "controlState")) throw new Error("Only controlState requires enabled, selected or toggle");
  return { condition, window, control: uiaSelector(control), timeoutMs, intervalMs };
}

export interface EventWait {
  condition: "window" | "windowGone" | "focusChanged" | "foregroundChanged" | ControlCondition;
  control?: Args["control"];
  title?: string;
  window?: string;
  focusId?: string;
  timeoutMs: number;
  intervalMs: number;
}

export function inputWait(spec: NonNullable<Args["waitFor"]>, guard?: string): EventWait {
  if (isControl(spec?.event)) {
    if (Object.keys(spec).some(k => !["event", "window", "control", "timeoutMs"].includes(k))) throw new Error("Unexpected control wait field");
    return controlWait(spec.event, spec.window ?? guard, spec.control, bounded(spec.timeoutMs ?? 5000, 50, 30_000, "timeoutMs"), 1000);
  }
  const conditions = { windowOpened: "window", windowClosed: "windowGone", focusChanged: "focusChanged",
    foregroundChanged: "foregroundChanged" } as const;
  if (!spec || !Object.hasOwn(conditions, spec.event)) throw new Error("Unknown waitFor event");
  const { event, title, window } = spec;
  const fields = event === "focusChanged" ? ["event", "timeoutMs"] : ["event", "timeoutMs", "title", "window"];
  if (Object.keys(spec).some(k => !fields.includes(k))) throw new Error("Unexpected waitFor field for " + event);
  if (title !== undefined && (typeof title !== "string" || !title.trim() || title.length > 240)) throw new Error("Invalid waitFor title");
  if (window !== undefined && (typeof window !== "string" || !/^\d{1,20}$/.test(window))) throw new Error("Invalid waitFor window ID");
  if ((event === "windowOpened" || event === "windowClosed") && !window && !title) throw new Error("Specify a waitFor window ID or title");
  return { condition: conditions[event], title, window, timeoutMs: bounded(spec.timeoutMs ?? 5000, 50, 30_000, "timeoutMs"), intervalMs: 1000 };
}

export function eventResult(data: any, wait: EventWait) {
  if (wait.control) {
    const valid = wait.condition === "controlGone" ? data?.control === null : data?.control?.role &&
      Object.entries(wait.control).every(([key, value]) => value === undefined || data.control[key] === value);
    if (data?.window?.id !== wait.window || (data.matched && !valid)) throw new Error("Invalid UIA wait result. Inspect before retrying.");
  }
  if (data?.source !== (wait.control ? "uia" : "winEvent") || data.condition !== wait.condition || typeof data.matched !== "boolean" ||
      data.timedOut !== !data.matched || ![data.waitedMs, data.samples, data.signals].every(n => Number.isSafeInteger(n) && n >= 0) ||
      !data.samples || (data.matched && wait.condition !== "windowGone" && !data.window?.id) ||
      (data.matched && wait.condition === "focusChanged" && !data.focusId)) {
    throw new Error("Invalid Windows event response. Observe before retrying.");
  }
  return data;
}

export async function waitUntil(args: Args, signal: AbortSignal, observe: Observation): Promise<Result> {
  const { condition, title, window, focusId } = args;
  const visual = condition === "changed" || condition === "stable";
  const byWindow = condition === "window" || condition === "windowGone";
  if (isControl(condition)) {
    if (!observe.nativeWait) throw new Error("UIA waits require Windows");
    if (Object.keys(args).some(k => !["action", "condition", "window", "control", "timeoutMs", "intervalMs"].includes(k))) throw new Error("Unexpected control wait field");
    return observe.nativeWait(controlWait(condition, window, args.control, bounded(args.timeoutMs ?? 5000, 50, 30000, "timeoutMs"),
      bounded(args.intervalMs ?? 1000, 50, 5000, "intervalMs")));
  }
  if (!visual && !byWindow && condition !== "focusChanged") throw new Error("Specify a waitUntil condition");
  const allowed = ["action", "condition", "timeoutMs", "intervalMs", ...(byWindow ? ["title", "window"]
    : visual ? ["captureAfter", "minChangedPixels", "minChangedWidth", "minChangedHeight", "tolerance", ...(condition === "stable" ? ["stableMs"] : [])] : ["focusId"])];
  const extra = Object.keys(args).find(key => !allowed.includes(key));
  if (extra) throw new Error(`Unexpected ${condition} wait field: ${extra}`);
  if (visual && !args.captureAfter) throw new Error("Specify captureAfter for a visual wait");
  if (byWindow && !window && !title?.trim()) throw new Error("Specify a window ID or title substring");
  if (condition === "focusChanged" && !focusId) throw new Error("Specify the previous focusId");
  const timeout = bounded(args.timeoutMs ?? 5000, 50, 30_000, "timeoutMs");
  const interval = bounded(args.intervalMs ?? 250, 50, 5000, "intervalMs");
  const stable = bounded(args.stableMs ?? 500, 50, 30_000, "stableMs");
  if (observe.nativeWait && !visual) {
    return observe.nativeWait({ condition, window, title, focusId, timeoutMs: timeout, intervalMs: args.intervalMs ?? 1000 });
  }
  const start = performance.now();
  const elapsed = () => performance.now() - start;
  const deadline = AbortSignal.timeout(timeout);
  const poll = AbortSignal.any([signal, deadline]);
  let samples = 0, quietSince = 0;
  let baseline: Frame | undefined;
  let last: Result = { data: {} };
  const finish = (matched: boolean): Result => ({ ...last, data: { ...last.data,
    condition, matched, timedOut: !matched, waitedMs: Math.round(elapsed()), samples } });
  try {
    while (elapsed() < timeout) {
      poll.throwIfAborted();
      let matched = false;
      if (visual) {
        const result = await observe.capture(poll);
        const current = frame(result, args);
        if (!baseline) {
          baseline = current;
          quietSince = elapsed();
          last = result;
        } else {
          const diff = compare(baseline, current, args);
          if (condition === "changed") matched = diff.changed;
          else if (diff.changed) {
            baseline = current;
            quietSince = elapsed();
          } else matched = elapsed() - quietSince >= stable;
          last = { ...result, data: { ...result.data, ...diff } };
        }
      } else if (byWindow) {
        const d = await observe.probe("windows", poll);
        const found = d.windows!.find(w => (!window || w.id === window)
          && (!title || w.title.toLowerCase().includes(title.toLowerCase())));
        if (!found && condition === "windowGone" && d.windows!.length >= 150) throw new Error("Window list truncated; cannot confirm disappearance");
        matched = condition === "window" ? !!found : !found;
        last = { data: { window: found ?? null } };
      } else {
        const d = await observe.probe("focus", poll);
        if (!d.focusAvailable || !d.focused?.focusId) throw new Error("Cannot identify keyboard focus");
        matched = d.focused.focusId !== focusId;
        last = { data: { focusId: d.focused.focusId, window: d.focused.window } };
      }
      samples++;
      signal.throwIfAborted();
      if (elapsed() >= timeout) break;
      if (matched) return finish(true);
      await delay(Math.min(interval, timeout - elapsed()), undefined, { signal: poll });
    }
  } catch (error) {
    signal.throwIfAborted();
    if (!deadline.aborted) throw error;
  }
  signal.throwIfAborted();
  return finish(false);
}
