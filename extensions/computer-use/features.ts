import type { Args } from "./computer.ts";
import { isBrowserRead } from "./browser.ts";

// These are capabilities of this tool, not an OS sandbox. Never accept a
// grant from a model argument, desktop response or stored conversation.
export const features = {
  capture: ["Screenshots", "Capture the target desktop, including verification crops.", true],
  pointer: ["Pointer", "Move, click, drag and scroll.", true],
  keyboard: ["Keyboard", "Type text and send shortcuts.", true],
  windowManagement: ["Manage windows", "Activate, arrange, minimize or request closure of application windows.", true],
  controls: ["Accessibility controls", "Inspect and operate supported native application controls.", true],
  browserRead: ["Browser inspection", "List pages, find elements and read container text and links via a local CDP debugging port, including internal pages.", true],
  browserInput: ["Browser input", "Operate inspected elements on the foreground page. Requires browser inspection.", false],
  clipboardRead: ["Read clipboard", "Check formats, allow pasting existing contents or expose text to the model and session history.", false],
  clipboardWrite: ["Write clipboard", "Replace or clear the clipboard, including copying a selection.", false],
  paste: ["Paste", "Paste supplied text temporarily or use existing contents with clipboard read access. Requires keyboard access.", false],
} as const;
export type Feature = keyof typeof features;
export const featureNames = Object.keys(features) as Feature[];
export type Scope = Readonly<Record<Feature, boolean>>;

export function featureDefaults(raw: unknown): Scope {
  const config = raw as Partial<Scope> | undefined;
  return Object.freeze(Object.fromEntries(featureNames.map(id => [id,
    config?.[id] === undefined ? features[id][2] : config[id] === true])) as Record<Feature, boolean>);
}

export function withGrants(defaults: Scope, args: string[]): Scope {
  const scope = { ...defaults };
  for (const token of args) {
    const name = token.slice(1) as Feature;
    if (!token.startsWith("+") || !Object.hasOwn(features, name)) {
      throw new Error(`Use /computer start +feature. Features: ${featureNames.join(", ")}`);
    }
    scope[name] = true;
  }
  return Object.freeze(scope);
}

export function authorize(args: Args, scope: Scope) {
  const need = (id: Feature) => {
    if (!scope[id]) throw new Error(`Computer feature ${id} is disabled for this session.`);
  };
  if (args.action === "screenshot" || args.captureAfter) need("capture");
  if (args.action === "window") need("windowManagement");
  if (args.action === "clipboard") {
    const op = args.operation;
    need(op === "read" || op === "status" || op === "paste" ? "clipboardRead" : "clipboardWrite");
    if (op === "copy" || op === "paste") need("keyboard");
    if (op === "paste") need("paste");
  }
  if (args.action === "browser") {
    need("browserRead");
    if (!isBrowserRead(args)) {
      need("browserInput");
      if (args.operation === "type") need("keyboard");
      if (args.operation === "click") need("pointer");
    }
  }
  if (["inspect", "find", "uia", "control"].includes(args.action)
    || args.condition?.startsWith("control") || args.waitFor?.event.startsWith("control")) need("controls");
  for (const step of args.action === "sequence" ? args.steps ?? [] : [args]) {
    if (step.action === "type" || step.action === "key") need("keyboard");
    if (step.method === "paste") need("paste");
    if (["move", "click", "doubleclick", "scroll", "mousedown", "mouseup", "drag"].includes(step.action)) need("pointer");
  }
}
