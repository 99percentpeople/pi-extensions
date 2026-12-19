export interface Point { x: number; y: number }
export interface Frame extends Point { angle: number }
export interface Rect extends Point { width: number; height: number }
export interface Monitor extends Rect { id: string; primary: boolean }
export interface DesktopWindow extends Rect { id: string; title: string; pid?: number; owner?: string }
export interface Focus {
  focusId: string;
  nativeInsert?: boolean;
  textInput?: boolean;
  imeMode?: "native" | "alphanumeric" | "closed" | "unknown";
  window: DesktopWindow;
  element?: { role?: string; name?: string; password?: boolean; enabled?: boolean; bounds?: Rect };
}
export interface Desktop {
  windowsSessionId?: number;
  monitors: Monitor[];
  cursor?: Point;
  systemCursor?: Point;
  windows?: DesktopWindow[];
  minimized?: DesktopWindow[];
  controls?: "uia" | "ax" | "atspi";
  nativeText?: boolean;
  capture: boolean;
  mouse: boolean;
  keyboard: boolean;
  focusAvailable: boolean;
  focused?: Focus;
  listWindows: boolean;
  uia: boolean;
  nativeEvents?: boolean;
  uiaActions?: boolean;
  notes: string[];
}

type Coordinate = string | number;
export interface Selection {
  monitor?: string;
  window?: string;
  scope?: "monitor" | "all" | "window" | "region";
  x?: Coordinate;
  y?: Coordinate;
  width?: Coordinate;
  height?: Coordinate;
}

export function isRect(r: Rect): boolean {
  return !!r && [r.x, r.y, r.width, r.height].every(n => Number.isSafeInteger(n) && Math.abs(n) <= 1_000_000)
    && r.width > 0 && r.height > 0;
}

function contains(r: Rect, p: Point): boolean {
  return p.x >= r.x && p.x < r.x + r.width && p.y >= r.y && p.y < r.y + r.height;
}

export function origin(d: Desktop): Point {
  const m = d.monitors.find(m => m.primary) ?? d.monitors[0];
  return { x: m.x + Math.floor(m.width / 2), y: m.y + Math.min(m.height - 1, 86) };
}

// Send eased fractions, never an old absolute starting point. Native input
// samples the shared pointer again after helper startup and SSH latency.
export function travel(from: Point | undefined, to: Point, pace: "normal" | "quick" = "normal",
  custom?: { durationMs?: number; moveSteps?: number; easing?: "linear" | "easeInOut" }) {
  const distance = from ? Math.hypot(to.x - from.x, to.y - from.y) : 0;
  const steps = custom?.moveSteps ?? (custom?.durationMs !== undefined
    ? Math.min(240, Math.ceil(custom.durationMs * 60 / 1000))
    : pace === "quick"
      ? Math.min(20, Math.max(10, Math.ceil(8 + Math.sqrt(distance) * 0.32)))
      : Math.min(58, Math.ceil(15 + Math.sqrt(distance) * 1.05)));
  return Array.from({ length: steps - 1 }, (_, index) => {
    const t = (index + 1) / steps;
    return custom?.easing === "linear" ? t : t * t * (3 - 2 * t);
  });
}

// Preview alone runs without moving the physical pointer.
export function approach(d: Desktop, to: Point, from = d.cursor, pace: "normal" | "quick" = "normal") {
  if (!from || !d.monitors.some(m => contains(m, from))) return;
  const dx = to.x - from.x, dy = to.y - from.y;
  if (Math.hypot(dx, dy) < 8) return;
  const fractions = travel(from, to, pace);
  // The resting tip points northwest. Turn along the shortest arc around
  // that tip, maintaining full heading through the middle of the flight.
  const heading = Math.atan2(dy, dx) * 180 / Math.PI + 135;
  const turn = heading > 180 ? heading - 360 : heading;
  const frames: Frame[] = [];
  for (const [i, ease] of fractions.entries()) {
    const t = (i + 1) / (fractions.length + 1);
    const u = Math.min(1, Math.min(t, 1 - t) * 4);
    const angle = Math.round(turn * u * u * (3 - 2 * u)) || 0;
    const p = { x: Math.round(from.x + dx * ease), y: Math.round(from.y + dy * ease), angle };
    if (d.monitors.some(m => contains(m, p))) frames.push(p);
  }
  return frames.length ? { from, frames } : undefined;
}

export function previewPath(d: Desktop) {
  const start = origin(d);
  let last = start;
  const frames: Frame[] = [];
  function visit(p: Point, pace: "normal" | "quick") {
    frames.push(...(approach(d, p, last, pace)?.frames ?? []), ...Array<Frame>(20).fill({ ...p, angle: 0 }));
    last = p;
  }
  for (const m of d.monitors) {
    const at = (x: number, y: number) => ({ x: m.x + Math.floor(m.width * x), y: m.y + Math.floor(m.height * y) });
    visit(at(0.25, 0.35), "normal");
    visit(at(0.73, 0.63), "quick");
    visit(at(0.42, 0.72), "quick");
  }
  visit(start, "normal");
  return frames;
}

function intersect(a: Rect, b: Rect): Rect {
  const x = Math.max(a.x, b.x);
  const y = Math.max(a.y, b.y);
  return { x, y, width: Math.min(a.x + a.width, b.x + b.width) - x,
    height: Math.min(a.y + a.height, b.y + b.height) - y };
}

function bounds(rects: Rect[]): Rect {
  const x = Math.min(...rects.map(r => r.x));
  const y = Math.min(...rects.map(r => r.y));
  return { x, y, width: Math.max(...rects.map(r => r.x + r.width)) - x,
    height: Math.max(...rects.map(r => r.y + r.height)) - y };
}

// Tiny arithmetic grammar. Only whitelisted variables, no JS evaluation or property access.
export function coordinate(value: Coordinate | undefined, vars: Map<string, number>, name: string): number {
  if (typeof value === "number" && Number.isSafeInteger(value)) return value;
  const invalid = (): never => { throw new Error(`Invalid ${name}. Use a screen integer or an expression like window.x + 20.`); };
  if (typeof value !== "string" || value.length > 128) return invalid();
  const tokens = value.match(/[a-zA-Z]+\.[a-zA-Z]+|\d+(?:\.\d+)?|\.\d+|\S/g) ?? [];
  let index = 0;
  function atom(): number {
    const token = tokens[index++];
    if (token === "-") return -atom();
    if (token === "+") return atom();
    if (token === "(") {
      const n = sum();
      if (tokens[index++] !== ")") return invalid();
      return n;
    }
    if (/^(?:\d|\.\d)/.test(token)) return Number(token);
    if (token?.startsWith("window.") && !vars.has("window.x")) {
      throw new Error(`Invalid ${name}. Set window to an ID from windows before using window.* expressions.`);
    }
    return vars.get(token) ?? invalid();
  }
  function product(): number {
    let v = atom();
    while (tokens[index] === "*" || tokens[index] === "/") {
      v = tokens[index++] === "*" ? v * atom() : v / atom();
      if (!Number.isFinite(v)) return invalid();
    }
    return v;
  }
  function sum(): number {
    let v = product();
    while (tokens[index] === "+" || tokens[index] === "-") {
      v = tokens[index++] === "+" ? v + product() : v - product();
    }
    return v;
  }
  const result = Math.round(sum());
  if (!Number.isSafeInteger(result) || index !== tokens.length) return invalid();
  return result;
}

export function geometry(d: Desktop, args: Selection) {
  if (!d.monitors.length || !d.monitors.every(isRect)) throw new Error("No usable screen geometry");
  const screen = bounds(d.monitors);
  const monitor = args.monitor === undefined
    ? d.monitors.find(m => m.primary) ?? d.monitors[0]
    : d.monitors.find(m => m.id === args.monitor);
  if (!monitor) throw new Error("Unknown monitor ID. Run status again.");
  const win = d.windows?.find(w => w.id === args.window);
  if (args.window !== undefined && (!win || !isRect(win))) throw new Error("Window not visible. Run windows again.");
  const vars = new Map<string, number>();
  function add(name: string, r: Rect) {
    for (const key of ["x", "y", "width", "height"] as const) vars.set(name + "." + key, r[key]);
    vars.set(name + ".left", r.x);
    vars.set(name + ".top", r.y);
    vars.set(name + ".right", r.x + r.width);
    vars.set(name + ".bottom", r.y + r.height);
    vars.set(name + ".centerX", r.x + Math.floor(r.width / 2));
    vars.set(name + ".centerY", r.y + Math.floor(r.height / 2));
  }
  add("screen", screen);
  add("monitor", monitor);
  if (win) add("window", win);
  if (d.cursor) {
    vars.set("cursor.x", d.cursor.x);
    vars.set("cursor.y", d.cursor.y);
  }
  function point(): Point {
    const p = { x: coordinate(args.x, vars, "x"), y: coordinate(args.y, vars, "y") };
    if (!d.monitors.some(r => contains(r, p))) throw new Error("Point is outside all monitors");
    return p;
  }
  const capture = (): Rect => {
    const region = [args.x, args.y, args.width, args.height].some(v => v !== undefined);
    const scope = args.scope ?? (region ? "region" : win ? "window" : "monitor");
    if (region && scope !== "region") throw new Error("Rectangle coordinates require region scope");
    let r: Rect;
    if (scope === "region") {
      r = { x: coordinate(args.x, vars, "x"), y: coordinate(args.y, vars, "y"),
        width: coordinate(args.width, vars, "width"), height: coordinate(args.height, vars, "height") };
      if (!isRect(r) || !contains(screen, r)
        || !contains(screen, { x: r.x + r.width - 1, y: r.y + r.height - 1 })) {
        throw new Error("Invalid region or region outside screen bounds");
      }
    } else if (scope === "window") {
      if (!win) throw new Error("Specify a window ID from windows");
      r = intersect(win, screen);
    } else if (scope === "all") r = screen;
    else if (scope === "monitor") r = monitor;
    else throw new Error("Invalid screenshot scope");
    if (!isRect(r) || !d.monitors.some(m => isRect(intersect(m, r)))) throw new Error("Area is off screen");
    if (r.width * r.height > 25_000_000) throw new Error("Use a smaller region (25 MP maximum)");
    return { x: r.x, y: r.y, width: r.width, height: r.height };
  };
  return { screen, win, point, capture, dimension: (value: Coordinate | undefined, name: string) => coordinate(value, vars, name) };
}
