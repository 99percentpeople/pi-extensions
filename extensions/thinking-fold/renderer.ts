import type { AssistantMessage } from "@earendil-works/pi-ai";
import {
  AssistantMessageComponent,
  truncateToVisualLines,
  type MarkdownTransformer,
} from "@earendil-works/pi-coding-agent";
import { Container, Markdown, Text, type Component, type MarkdownTheme } from "@earendil-works/pi-tui";
import { resolveConfiguredThinkingBehavior } from "./model-behaviors.ts";

export type ThinkingFoldMode = "auto" | "trace" | "summary";
export type ThinkingStreamingBehavior = "auto" | "preview" | "collapse";
export type ThinkingCompletedBehavior = "auto" | "collapse" | "preview" | "full";
type EffectiveThinkingDisplayBehavior = Exclude<ThinkingCompletedBehavior, "auto">;

export interface ThinkingFoldOptions {
  mode: ThinkingFoldMode;
  previewLines: number;
  streamingBehavior: ThinkingStreamingBehavior;
  completedBehavior: ThinkingCompletedBehavior;
  /** @deprecated Use completedBehavior instead. */
  autoCollapse?: boolean;
  toggleKey: string;
}

export interface ThinkingTiming {
  startedAt: number;
  completedAt?: number;
}

export interface ThinkingDisplayState {
  timing?: ThinkingTiming;
  now?: number;
}

export const DEFAULT_THINKING_CURSOR_LABEL = "Thinking...";

export const DEFAULT_THINKING_FOLD_OPTIONS: ThinkingFoldOptions = {
  mode: "auto",
  previewLines: 5,
  streamingBehavior: "auto",
  completedBehavior: "auto",
  toggleKey: "",
};

function normalizedOptions(options: Partial<ThinkingFoldOptions>): ThinkingFoldOptions {
  const previewLines = options.previewLines ?? DEFAULT_THINKING_FOLD_OPTIONS.previewLines;
  const completedBehavior =
    options.completedBehavior === "auto" ||
    options.completedBehavior === "collapse" ||
    options.completedBehavior === "preview" ||
    options.completedBehavior === "full"
      ? options.completedBehavior
      : options.autoCollapse === false
        ? "preview"
        : options.autoCollapse === true
          ? "collapse"
          : DEFAULT_THINKING_FOLD_OPTIONS.completedBehavior;
  return {
    mode: options.mode ?? DEFAULT_THINKING_FOLD_OPTIONS.mode,
    previewLines:
      Number.isInteger(previewLines) && previewLines > 0
        ? previewLines
        : DEFAULT_THINKING_FOLD_OPTIONS.previewLines,
    streamingBehavior:
      options.streamingBehavior === "auto" ||
      options.streamingBehavior === "collapse" ||
      options.streamingBehavior === "preview"
        ? options.streamingBehavior
        : DEFAULT_THINKING_FOLD_OPTIONS.streamingBehavior,
    completedBehavior,
    toggleKey: options.toggleKey?.trim() ?? "",
  };
}

function cleanSummaryHeadline(value: string): string {
  const cleaned = value
    .replace(/^\s{0,3}#{1,6}\s+/, "")
    .replace(/^\s*[-*+]\s+/, "")
    .replace(/^\*\*(.*?)\*\*$/, "$1")
    .replace(/^__(.*?)__$/, "$1")
    .replace(/^\*\*/, "")
    .replace(/\*\*$/, "")
    .replace(/\s+/g, " ")
    .trim();
  return Array.from(cleaned).length > 96
    ? `${Array.from(cleaned).slice(0, 95).join("")}…`
    : cleaned;
}

function latestSummaryHeadlineFromText(text: string): string | undefined {
  const boldHeadings = [...text.matchAll(/^\s*\*\*(.+?)\*\*\s*$/gm)];
  const boldHeadline = boldHeadings.at(-1)?.[1];
  if (boldHeadline?.trim()) return cleanSummaryHeadline(boldHeadline);

  const latestParagraph = text
    .trim()
    .split(/\n\s*\n/)
    .filter((paragraph) => paragraph.trim())
    .at(-1);
  const latestLine = latestParagraph
    ?.split("\n")
    .map((line) => line.trim())
    .find(Boolean);
  const headline = latestLine ? cleanSummaryHeadline(latestLine) : "";
  return headline || undefined;
}

export function extractLatestSummaryHeadline(message: AssistantMessage): string | undefined {
  for (let index = message.content.length - 1; index >= 0; index -= 1) {
    const block = message.content[index];
    if (block?.type !== "thinking" || !block.thinking.trim()) continue;
    return latestSummaryHeadlineFromText(block.thinking);
  }
  return undefined;
}

export function resolveThinkingBehavior(
  message: AssistantMessage,
  mode: ThinkingFoldMode,
): Exclude<ThinkingFoldMode, "auto"> {
  if (mode !== "auto") return mode;
  return resolveConfiguredThinkingBehavior(message) ?? "trace";
}

export function resolveThinkingDisplayBehavior(
  message: AssistantMessage,
  options: Pick<ThinkingFoldOptions, "mode" | "streamingBehavior" | "completedBehavior">,
  completed: boolean,
): EffectiveThinkingDisplayBehavior {
  if (completed) {
    return options.completedBehavior === "auto" ? "collapse" : options.completedBehavior;
  }
  if (options.streamingBehavior !== "auto") return options.streamingBehavior;
  return resolveThinkingBehavior(message, options.mode) === "summary" ? "collapse" : "preview";
}

export function formatThinkingSeconds(milliseconds: number): string {
  return `${(Math.max(0, milliseconds) / 1000).toFixed(1)}s`;
}

export function formatStreamingThinkingSeconds(milliseconds: number): string {
  return `${Math.floor(Math.max(0, milliseconds) / 1000)}s`;
}

export function createThinkingCursorLabel(message: AssistantMessage, mode: ThinkingFoldMode): string {
  const headline = resolveThinkingBehavior(message, mode) === "summary"
    ? extractLatestSummaryHeadline(message)
    : undefined;
  return headline ?? DEFAULT_THINKING_CURSOR_LABEL;
}

function thinkingLabel(timing: ThinkingTiming | undefined, now: number, toggleKey: string): string {
  const duration = formatThinkingSeconds(timing ? (timing.completedAt ?? now) - timing.startedAt : 0);
  const title = timing?.completedAt === undefined ? "Thinking" : "Thought for";
  return `${title} ${duration}${toggleKey ? `  (${toggleKey} to expand)` : ""}`;
}

/** @deprecated Source-level compatibility helper. The TUI folds rendered Markdown instead. */
export function createThinkingDisplayMessage(
  message: AssistantMessage,
  options: ThinkingFoldOptions,
  expanded: boolean,
  width: number,
  outputPad = 1,
  display: ThinkingDisplayState = {},
): AssistantMessage {
  if (expanded) return message;
  const first = message.content.findIndex((block) => block.type === "thinking");
  if (first === -1) return message;

  const behavior = resolveThinkingDisplayBehavior(message, options, display.timing?.completedAt !== undefined);
  let canExpand = false;
  const content = message.content.map((block) => {
    if (block.type !== "thinking" || behavior === "full") return block;
    if (behavior === "collapse") {
      canExpand ||= !!block.thinking.trim();
      return { ...block, thinking: "" };
    }
    const stable = block.thinking.replace(/\r\n|\r/g, "\n").replace(/\t/g, "   ").replace(/\n+$/, "");
    const result = truncateToVisualLines(stable, options.previewLines, Math.max(10, width - outputPad * 2));
    canExpand ||= result.skippedCount > 0;
    return { ...block, thinking: result.visualLines.map((line) => line.trimEnd()).join("\n").replace(/\n+$/, "") };
  });
  const block = content[first];
  if (block.type === "thinking") {
    const label = thinkingLabel(display.timing, display.now ?? Date.now(), canExpand ? options.toggleKey : "");
    content[first] = { ...block, thinking: block.thinking ? `${label}\n${block.thinking}` : label };
  }
  return { ...message, content };
}

export interface ThinkingFoldPatchHandle {
  readonly options: ThinkingFoldOptions;
  updateOptions(options: Partial<ThinkingFoldOptions>): void;
  setMessageTiming(timestamp: number, timing: ThinkingTiming): void;
  beginMessage(message: AssistantMessage, startedAt?: number, contentIndex?: number): void;
  completeMessage(message: AssistantMessage, completedAt?: number): void;
  tick(now?: number): void;
  dispose(): void;
}

// Pi exposes a single hidden label for the entire transcript. Decorate only
// the native hidden labels for per-message timers and visual-line previews.
// Pi owns visibility, keyboard dispatch, mouse targets and the source message.
interface AssistantLayout {
  readonly hideThinkingBlock?: boolean;
  readonly hiddenThinkingLabel?: string;
  readonly markdownTheme?: MarkdownTheme;
  readonly outputPad?: number;
  readonly markdownTransformers?: readonly MarkdownTransformer[];
  readonly messageId?: string;
  readonly timestamp?: string;
  readonly isStreaming?: boolean;
}

interface PatchRecord {
  owners: number;
  options: ThinkingFoldOptions;
  now: number;
  timings: Map<number, ThinkingTiming[]>;
  originalUpdate: AssistantMessageComponent["updateContent"];
  patchedUpdate: AssistantMessageComponent["updateContent"];
  styleLabel(text: string): string;
  readToggleKey?: () => string;
}

const PATCH_SYMBOL = Symbol.for("@99percentpeople/pi-thinking-fold/hidden-labels");

// Pi merges adjacent thinking items into one region and skips empty runs.
// Count only earlier runs, including when the new item is still empty.
function previousThinkingRuns(message: AssistantMessage, contentIndex: number): number {
  let runs = 0;
  let visible = false;
  for (const part of message.content.slice(0, contentIndex)) {
    if (part.type === "thinking") {
      visible ||= !!part.thinking.trim();
    } else if (visible) {
      runs++;
      visible = false;
    }
  }
  return runs;
}

/** Pi 0.85+ wraps each nonempty thinking run, and only those runs, in a MouseRegion. */
function thinkingRegions(container: Container) {
  return container.children.flatMap((region, index) => {
    const child = (region as { readonly child?: Component }).child;
    return region.handleMouse && (child instanceof Text || child instanceof Markdown)
      ? [{ region, index, child }]
      : [];
  });
}

function decorateHiddenLabels(component: AssistantMessageComponent, message: AssistantMessage, record: PatchRecord): void {
  const container = component.children[0];
  const lastThinking = message.content.findLast(part => part.type === "thinking");
  if (!(container instanceof Container) || !lastThinking) return;
  const layout = component as unknown as AssistantLayout;
  const regions = thinkingRegions(container);
  // Pi creates no region until the first nonempty delta of a run. The next
  // slot has its own timer only if this isn't part of an existing region.
  if (layout.isStreaming && layout.hideThinkingBlock && layout.hiddenThinkingLabel?.trim()
    && !lastThinking.redacted && !lastThinking.thinking.trim() && record.timings.get(message.timestamp)?.[regions.length]) {
    const label = new Text("", layout.outputPad, 0);
    const needsSpacer = !container.children.length || regions.at(-1)?.index === container.children.length - 1;
    container.addChild({
      invalidate: () => label.invalidate(),
      render(width) {
        const timing = record.timings.get(message.timestamp)?.[regions.length];
        if (!timing || timing.completedAt !== undefined) return [];
        label.setText(record.styleLabel(thinkingLabel(timing, record.now, "")));
        return needsSpacer ? ["", ...label.render(width)] : label.render(width);
      },
    });
  }
  if (!regions.some(({ child }) => child instanceof Text)) return;

  // Ask Pi itself for the formatted runs, lazily and only for preview/full.
  // The detached component never handles input or changes the real row's state.
  let bodies: Markdown[] | undefined;
  function previewBody(run: number): Markdown | undefined {
    if (!bodies) {
      const preview = new AssistantMessageComponent(
        undefined, false, layout.markdownTheme, undefined, layout.outputPad,
        layout.markdownTransformers, layout.messageId, layout.timestamp,
      );
      record.originalUpdate.call(preview, message, layout.isStreaming);
      const content = preview.children[0];
      bodies = content instanceof Container
        ? thinkingRegions(content).flatMap(({ child }) => child instanceof Markdown ? [child] : [])
        : [];
    }
    return bodies.length === regions.length ? bodies[run] : undefined;
  }

  regions.forEach(({ region, index, child }, run) => {
    if (!(child instanceof Text)) return; // An expanded run stays entirely native.
    const label = new Text("", layout.outputPad, 0);
    container.children[index] = {
      handleMouse: region.handleMouse?.bind(region),
      invalidate() {
        region.invalidate();
        label.invalidate();
        bodies?.[run]?.invalidate();
      },
      render(width) {
        const timings = record.timings.get(message.timestamp);
        // Restored messages only have a message-level duration.
        const timing = timings?.[run] ?? timings?.[0];
        if (!record.owners || !timing) return region.render(width);
        const { options } = record;
        const behavior = resolveThinkingDisplayBehavior(message, options, timing.completedAt !== undefined);
        const lines = behavior === "collapse" ? [] : previewBody(run)?.render(width);
        if (!lines) return region.render(width);
        const hidden = behavior === "collapse" || (behavior === "preview" && lines.length > options.previewLines);
        // A global toggle would hide all runs, not open a locally folded one.
        const key = hidden && layout.hideThinkingBlock !== false ? record.readToggleKey?.() ?? options.toggleKey : "";
        label.setText(record.styleLabel(thinkingLabel(timing, record.now, key)));
        const header = label.render(width);
        if (!lines.length) return header;
        return header.concat(behavior === "preview" ? lines.slice(-options.previewLines) : lines);
      },
    };
  });
}

export function installThinkingFoldPatch(
  options: Partial<ThinkingFoldOptions> = {},
  styleLabel: (text: string) => string = (text) => text,
  readToggleKey?: () => string,
): ThinkingFoldPatchHandle {
  const prototype = AssistantMessageComponent.prototype as AssistantMessageComponent & { [PATCH_SYMBOL]?: PatchRecord };
  if (typeof prototype.updateContent !== "function" || typeof prototype.render !== "function") {
    throw new Error("Pi's AssistantMessageComponent rendering API is unavailable");
  }
  const record: PatchRecord = prototype[PATCH_SYMBOL] ?? {
    owners: 0,
    options: normalizedOptions(options),
    now: Date.now(),
    timings: new Map<number, ThinkingTiming[]>(),
    originalUpdate: prototype.updateContent,
    patchedUpdate(this: AssistantMessageComponent, message, isStreaming) {
      record.originalUpdate.call(this, message, isStreaming);
      if (record.owners) decorateHiddenLabels(this, message, record);
    },
    styleLabel,
    readToggleKey,
  };
  if (!record.owners) {
    prototype[PATCH_SYMBOL] = record;
    prototype.updateContent = record.patchedUpdate;
  } else {
    record.options = normalizedOptions({ ...record.options, ...options });
  }
  record.owners++;
  let disposed = false;
  return {
    get options() { return { ...record.options }; },
    updateOptions(next) {
      record.options = normalizedOptions({ ...record.options, ...next });
    },
    setMessageTiming(timestamp, timing) {
      record.timings.set(timestamp, [{ ...timing }]);
    },
    beginMessage(message, startedAt = Date.now(), contentIndex = 0) {
      const run = previousThinkingRuns(message, contentIndex);
      const timings = run ? record.timings.get(message.timestamp) ?? [] : [];
      timings[run] = { startedAt };
      record.timings.set(message.timestamp, timings);
      record.now = startedAt;
    },
    completeMessage(message, completedAt = Date.now()) {
      const timing = record.timings.get(message.timestamp)?.at(-1);
      if (timing?.completedAt !== undefined) return;
      if (timing) timing.completedAt = completedAt;
      else record.timings.set(message.timestamp, [{ startedAt: Math.min(message.timestamp, completedAt), completedAt }]);
      record.now = completedAt;
    },
    tick(now = Date.now()) { record.now = now; },
    dispose() {
      if (disposed) return;
      disposed = true;
      if (--record.owners || prototype[PATCH_SYMBOL] !== record) return;
      // A later extension may have wrapped ours. Leave its method intact.
      if (prototype.updateContent === record.patchedUpdate) prototype.updateContent = record.originalUpdate;
      delete prototype[PATCH_SYMBOL];
      record.timings.clear();
    },
  };
}
