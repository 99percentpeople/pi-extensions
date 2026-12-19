import { keyHint, keyText, type KeybindingHints } from "@earendil-works/pi-coding-agent";
import type { Component, TUI } from "@earendil-works/pi-tui";

const EXPAND = "app.tools.expand";

/** Tool rows get the host's formatters. Older hosts don't inject them. */
export function toolExpansionHint(context: Partial<KeybindingHints>, expanded = false): string {
  if (context.keyText?.(EXPAND) === "") return "";
  return context.keyHint?.(EXPAND, expanded ? "to collapse" : "to expand")
    ?? (expanded ? "collapse tools to hide" : "expand tools to view");
}

/** Like Pi's tool rows, a click affects just this widget until the next global toggle. */
export function expandableTaskWidget(
  tui: TUI,
  options: {
    getToolsExpanded(): boolean;
    canExpand(): boolean;
    render(width: number, expanded: boolean, hint: string): string[];
    dispose(): void;
  },
): Component & { dispose(): void } {
  let lastGlobal: boolean | undefined;
  let expanded = false;
  let clickableRows = 0;
  return {
    render(width) {
      const global = options.getToolsExpanded();
      const overflow = options.canExpand();
      if (lastGlobal !== global || !overflow) expanded = global;
      lastGlobal = global;
      // The global shortcut won't flip a widget already in the opposite state.
      const hint = overflow && expanded === global ? toolExpansionHint({ keyHint, keyText }, expanded) : "";
      const lines = options.render(width, expanded, hint);
      clickableRows = overflow && tui.mode === "fullscreen" ? lines.length : 0;
      return lines;
    },
    handleMouse(event) {
      if (event.type !== "click" || event.button !== "left" || event.y < 0 || event.y >= clickableRows
        || event.shift || event.ctrl || event.alt) return undefined;
      expanded = !expanded;
      return { handled: true };
    },
    invalidate() {},
    dispose() {
      clickableRows = 0;
      options.dispose();
    },
  };
}
