import type { Args } from "./computer.ts";

// Only these operations may bypass the desktop/input gates. Unknown operations
// are never treated as observations, even if they carry a valid tab ID.
export function isBrowserRead({ action, operation }: Args): boolean {
  return action === "browser" && (operation === "tabs" || operation === "dom" || operation === "find");
}

const tabs = 'Use action:"browser", operation:"tabs" for page IDs.';
const dom = 'Get a dom: element and its listed operations from action:"browser", operation:"dom" or "find" with tab.';
const input = 'Use action:"browser" with operation:"click", "focus" or "type" as listed, window (foreground ID from windows), tab and element (dom: reference).';

// Diagnose a wrong namespace before a controls grant, desktop probe or general
// field validation can mask it. Never redirect an operation to another provider.
export function checkBrowserTarget(args: Args): void {
  const { action, operation, window, tab, element } = args;
  if (action !== "browser") {
    if (element?.startsWith("dom:")) throw new Error(`dom: is a browser element, not a native control. ${input} ${tabs}`);
    if (action === "find" && tab !== undefined) throw new Error('For DOM search use action:"browser", operation:"find" with tab and control. Native find uses window.');
    if (tab !== undefined) throw new Error(`Only action:"browser" accepts tab. ${tabs}`);
    return;
  }
  if (operation === "tabs") return;
  if (operation === "dom" || operation === "find") {
    if (!tab) throw new Error(`Browser ${operation} requires tab. ${tabs}`);
    return;
  }
  if (operation !== "click" && operation !== "focus" && operation !== "type") {
    throw new Error(`Browser operations: tabs, dom, find, click, focus, type. ${element ? input : tabs}`);
  }
  if (element && !element.startsWith("dom:")) throw new Error(`Native references use action:"control" with window. ${dom}`);
  const missing = [!window && "window", !tab && "tab", !element && "element", operation === "type" && !args.text && "text"].filter(Boolean);
  if (missing.length) throw new Error(`Browser ${operation} missing: ${missing.join(", ")}. ${input}${!tab ? ` ${tabs}` : ""}${!element ? ` ${dom}` : ""}`);
  if (!/^dom:[a-f0-9]{24}$/.test(element!)) throw new Error(dom);
}
