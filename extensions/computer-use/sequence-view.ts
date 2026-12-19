import { stripVTControlCharacters } from "node:util";
import type { Theme } from "@earendil-works/pi-coding-agent";
import { Text, truncateToWidth, visibleWidth, type Component } from "@earendil-works/pi-tui";
import type { Args } from "./computer.ts";
import { chord } from "./keyboard.ts";

const arrow = " → ";
export const stepCount = (count: number) => `${count} step${count === 1 ? "" : "s"}`;

// Pi inserts full ANSI resets around the ellipsis even for plain input.
// Remove them before styling so the enclosing tool box keeps its background.
export function truncatePlain(text: string, width: number): string {
  return stripVTControlCharacters(truncateToWidth(text, width));
}

// Show the original gesture, not its expanded wire steps. Arguments may
// still be streaming; never render literal text, coordinates or focus IDs.
function label(step: NonNullable<Args["steps"]>[number]) {
  if (step?.action === "type" && step.method === "paste") return "paste";
  if (step?.action === "wait" && Number.isSafeInteger(step.ms)) return `wait ${step.ms}ms`;
  if (step?.action === "key" && typeof step.key === "string") {
    try {
      chord(step.key);
      return `key ${step.key.replace(/\s/g, "")}`;
    } catch { return "key"; }
  }
  return typeof step?.action === "string" && /^[a-z]{1,12}$/.test(step.action) ? step.action : "?";
}

export function sequenceCall(steps: NonNullable<Args["steps"]>, suffix: string, theme: Theme, expanded: boolean): Component {
  const title = theme.fg("toolTitle", theme.bold("computer")) + " ";
  const prefix = title + theme.fg("accent", "sequence ");
  const labels = steps.map(label);
  const full = labels.join(arrow);
  if (expanded) return new Text(prefix + theme.fg("accent", full + suffix), 0, 0);

  const short = labels.map(s => s.split(" ", 1)[0]);
  const total = stepCount(steps.length);
  // First, last, second, penultimate, ... in terms of the user's steps.
  const priority = labels.map((_, i) => i % 2 ? labels.length - 1 - Math.floor(i / 2) : i / 2);
  function fit(width: number) {
    if (visibleWidth(full) <= width) return full;
    const names = [...short];
    let keep = names.length;
    if (visibleWidth(names.join(arrow)) > width) {
      keep = 0;
      let left = width;
      for (const [i, index] of priority.entries()) {
        left -= visibleWidth(short[index] + arrow);
        if (left < 0) break;
        if (i > 0 && visibleWidth(stepCount(names.length - i - 1)) <= left) keep = i + 1;
      }
      if (!keep) return total;
    }
    const join = () => keep === names.length ? names.join(arrow) : [...names.slice(0, Math.ceil(keep / 2)),
      stepCount(names.length - keep), ...names.slice(-Math.floor(keep / 2))].join(arrow);
    // Spend spare columns on shortcut names and wait durations, ends first.
    let spare = width - visibleWidth(join());
    for (const i of priority.slice(0, keep)) {
      const cost = visibleWidth(labels[i]) - visibleWidth(short[i]);
      if (cost <= spare) { names[i] = labels[i]; spare -= cost; }
    }
    return join();
  }
  return {
    invalidate() {},
    render(width) {
      if (width <= visibleWidth(title)) return [theme.fg("toolTitle", theme.bold(truncatePlain("computer", width)))];
      const available = width - visibleWidth(prefix);
      let preview = fit(available - visibleWidth(suffix));
      let tail = suffix;
      if (preview === total && suffix) {
        preview = fit(available);
        if (preview !== total || visibleWidth(total + suffix) > available) tail = "";
      }
      const heading = available < visibleWidth(preview) ? title : prefix;
      return [heading + theme.fg("accent", truncatePlain(preview + tail, width - visibleWidth(heading)))];
    },
  };
}
