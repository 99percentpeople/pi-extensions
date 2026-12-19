import type { AssistantMessage, AssistantMessageEvent } from "@earendil-works/pi-ai";
import { registerExtensionSettings } from "@99percentpeople/pi-shared-settings";
import {
  keyText,
  VERSION,
  type ExtensionAPI,
  type ExtensionContext,
} from "@earendil-works/pi-coding-agent";
import {
  configToRenderOptions,
  loadThinkingFoldConfig,
  saveThinkingFoldConfig,
  THINKING_FOLD_SETTINGS_NAMESPACE,
  type ThinkingFoldConfig,
} from "./config.ts";
import {
  createThinkingCursorLabel,
  DEFAULT_THINKING_CURSOR_LABEL,
  installThinkingFoldPatch,
  type ThinkingFoldPatchHandle,
} from "./renderer.ts";

const ITEM_TIMER_INTERVAL_MS = 1000;
const MIN_SUMMARY_CURSOR_MS = 1000;
const RENDER_BRIDGE_WIDGET = "thinking-fold-render-bridge";

const STREAMING_BEHAVIOR_LABELS: Record<ThinkingFoldConfig["streamingBehavior"], string> = {
  auto: "Auto",
  preview: "Preview",
  collapse: "Collapse",
};
const COMPLETED_BEHAVIOR_LABELS: Record<ThinkingFoldConfig["completedBehavior"], string> = {
  auto: "Auto",
  collapse: "Collapse",
  preview: "Preview",
  full: "Full",
};

export function endsThinkingPhase(type: AssistantMessageEvent["type"]): boolean {
  return (
    type === "thinking_end" ||
    type === "text_start" ||
    type === "text_delta" ||
    type === "toolcall_start" ||
    type === "toolcall_delta"
  );
}

export function remainingSummaryCursorMs(
  firstVisibleAt: number,
  completedAt: number,
  minimumMs = MIN_SUMMARY_CURSOR_MS,
): number {
  return Math.max(0, minimumMs - Math.max(0, completedAt - firstVisibleAt));
}

function restoreTimings(ctx: ExtensionContext, patch: ThinkingFoldPatchHandle): void {
  for (const entry of ctx.sessionManager.getEntries()) {
    if (entry.type !== "message" || entry.message.role !== "assistant") continue;
    const message = entry.message;
    if (!message.content.some((block) => block.type === "thinking" && block.thinking.trim())) continue;

    const completedAt = Date.parse(entry.timestamp);
    const startedAt = Number.isFinite(message.timestamp) ? message.timestamp : completedAt;
    patch.setMessageTiming(message.timestamp, {
      startedAt: Math.min(startedAt, completedAt),
      completedAt,
    });
  }
}

function lineValues(current: number): string[] {
  return [...new Set([1, 3, 5, 8, 10, 15, 20, current])]
    .sort((left, right) => left - right)
    .map(String);
}

export default function (pi: ExtensionAPI) {
  let config = loadThinkingFoldConfig();
  let patch: ThinkingFoldPatchHandle | undefined;
  let requestRender: (() => void) | undefined;
  let itemTimer: ReturnType<typeof setInterval> | undefined;
  let summaryHoldTimer: ReturnType<typeof setTimeout> | undefined;
  let thinkingStartedAt: number | undefined;
  let lastWorkingMessage: string | undefined;
  let summaryFirstVisibleAt: number | undefined;
  let holdingSummaryCursor = false;
  let currentAssistant: AssistantMessage | undefined;
  let thinkingIndex: number | undefined;
  let thinkingCompleted = false;

  const stopItemTimer = () => {
    if (itemTimer) clearInterval(itemTimer);
    itemTimer = undefined;
  };

  const renderThinkingCursor = (ctx: ExtensionContext, now = Date.now()) => {
    if (
      ctx.mode !== "tui" ||
      thinkingStartedAt === undefined ||
      (thinkingCompleted && !holdingSummaryCursor) ||
      !currentAssistant ||
      !patch
    ) {
      return;
    }
    const item = thinkingIndex === undefined ? undefined : currentAssistant.content[thinkingIndex];
    const label = item?.type === "thinking" && !item.thinking.trim()
      ? DEFAULT_THINKING_CURSOR_LABEL
      : createThinkingCursorLabel(currentAssistant, patch.options.mode);
    if (label !== DEFAULT_THINKING_CURSOR_LABEL) summaryFirstVisibleAt ??= now;
    if (label === lastWorkingMessage) return;
    lastWorkingMessage = label;
    ctx.ui.setWorkingMessage(label);
  };

  const refreshItemTimer = (now = Date.now()) => {
    if (!patch || thinkingStartedAt === undefined || thinkingCompleted) return;
    patch.tick(now);
    requestRender?.();
  };

  const startItemTimer = (now: number) => {
    if (itemTimer) return;
    refreshItemTimer(now);
    itemTimer = setInterval(() => refreshItemTimer(), ITEM_TIMER_INTERVAL_MS);
  };

  const clearSummaryHold = () => {
    if (summaryHoldTimer) clearTimeout(summaryHoldTimer);
    summaryHoldTimer = undefined;
    holdingSummaryCursor = false;
  };

  const showResponding = (ctx: ExtensionContext) => {
    clearSummaryHold();
    stopItemTimer();
    lastWorkingMessage = "Responding...";
    ctx.ui.setWorkingMessage(lastWorkingMessage);
  };

  const applyConfig = (next: ThinkingFoldConfig, ctx: ExtensionContext) => {
    config = next;
    patch?.updateOptions(configToRenderOptions(config));
    requestRender?.();
    try {
      saveThinkingFoldConfig(config);
    } catch (error) {
      ctx.ui.notify(
        `Failed to save thinking-fold settings: ${error instanceof Error ? error.message : String(error)}`,
        "error",
      );
    }
    if (thinkingIndex !== undefined) {
      lastWorkingMessage = undefined;
      renderThinkingCursor(ctx);
    }
  };

  registerExtensionSettings(pi, {
    namespace: THINKING_FOLD_SETTINGS_NAMESPACE,
    title: "Thinking Fold",
    settings: () => [
      {
        id: "foldThreshold",
        label: "Fold after lines",
        description: "Show at most this many terminal-visible lines in a preview",
        currentValue: String(config.foldThreshold),
        values: lineValues(config.foldThreshold),
      },
      {
        id: "streamingBehavior",
        label: "While thinking",
        description: "Auto hides summaries and previews traces while they stream",
        currentValue: STREAMING_BEHAVIOR_LABELS[config.streamingBehavior],
        values: Object.values(STREAMING_BEHAVIOR_LABELS),
      },
      {
        id: "completedBehavior",
        label: "After thinking",
        description: "Auto hides completed content for every model",
        currentValue: COMPLETED_BEHAVIOR_LABELS[config.completedBehavior],
        values: Object.values(COMPLETED_BEHAVIOR_LABELS),
      },
    ],
    onChange: (id, value, ctx) => {
      // UI labels are sentence-cased; renderer options and saved values stay lowercase.
      const behavior = value.toLowerCase();
      if (id === "foldThreshold") {
        applyConfig({ ...config, foldThreshold: Number(value) }, ctx);
      } else if (
        id === "streamingBehavior" &&
        (behavior === "auto" || behavior === "preview" || behavior === "collapse")
      ) {
        applyConfig({ ...config, streamingBehavior: behavior }, ctx);
      } else if (
        id === "completedBehavior" &&
        (behavior === "auto" || behavior === "collapse" || behavior === "preview" || behavior === "full")
      ) {
        applyConfig({ ...config, completedBehavior: behavior }, ctx);
      }
    },
  });

  pi.on("session_start", (_event, ctx) => {
    if (ctx.mode !== "tui" || patch) return;
    // Pi handles app.thinking.toggle and per-run clicks. Only the live timer
    // and changes to preview settings need a redraw request from us.
    ctx.ui.setWidget(RENDER_BRIDGE_WIDGET, (tui) => {
      requestRender = () => tui.requestRender();
      return {
        render: () => [],
        invalidate() {},
        dispose() { requestRender = undefined; },
      };
    }, { placement: "belowEditor" });

    // Pi reloads keybindings after session_start. Only the native fallback
    // label is static; the timer reads the current binding at render time.
    const readToggleKey = () => keyText("app.thinking.toggle");
    const toggleKey = readToggleKey();
    const hint = toggleKey ? `  (${toggleKey} to expand)` : "";
    try {
      patch = installThinkingFoldPatch(configToRenderOptions(config), text => {
        const theme = ctx.ui.theme;
        return theme.italic(theme.fg("thinkingText", text));
      }, readToggleKey);
      restoreTimings(ctx, patch);
    } catch (error) {
      patch?.dispose();
      patch = undefined;
      ctx.ui.setWidget(RENDER_BRIDGE_WIDGET, undefined);
      const reason = error instanceof Error ? error.message : String(error);
      ctx.ui.notify(`thinking-fold using native labels on Pi ${VERSION}: ${reason}`, "warning");
    }
    ctx.ui.setHiddenThinkingLabel?.(`${DEFAULT_THINKING_CURSOR_LABEL}${hint}`);
  });

  pi.on("message_start", (event, ctx) => {
    if (event.message.role !== "assistant" || ctx.mode !== "tui" || !patch) return;
    currentAssistant = event.message;
    thinkingIndex = undefined;
    thinkingCompleted = false;
    clearSummaryHold();
    summaryFirstVisibleAt = undefined;
    thinkingStartedAt = Date.now();
    lastWorkingMessage = undefined;
    patch.beginMessage(event.message, thinkingStartedAt);
    renderThinkingCursor(ctx, thinkingStartedAt);
  });

  pi.on("message_update", (event, ctx) => {
    if (event.message.role !== "assistant" || ctx.mode !== "tui" || !patch) return;
    currentAssistant = event.message;

    const update = event.assistantMessageEvent;
    // A provider may finish an earlier item after a new one has begun.
    if (thinkingIndex !== undefined && "contentIndex" in update && update.contentIndex < thinkingIndex) return;
    if (update.type === "thinking_start" || update.type === "thinking_delta" || update.type === "thinking_end") {
      const index = update.contentIndex;
      const now = Date.now();
      if (index !== thinkingIndex) {
        // thinking_end closes an item, not necessarily the whole reply. Pi
        // groups adjacent items, but text or a tool starts a separate run.
        const separateRun = index > 0 && event.message.content[index - 1]?.type !== "thinking";
        if (separateRun) thinkingStartedAt = now;
        if (thinkingCompleted || separateRun) {
          thinkingCompleted = false;
          patch.beginMessage(event.message, thinkingStartedAt, index);
        }
        thinkingIndex = index;
        clearSummaryHold();
        summaryFirstVisibleAt = undefined;
      }
      if (!thinkingCompleted) {
        startItemTimer(now);
        renderThinkingCursor(ctx, now);
      }
    }

    if (thinkingIndex !== undefined && !thinkingCompleted && endsThinkingPhase(update.type)) {
      // OpenAI-compatible providers such as DeepSeek may emit thinking_end only
      // after the entire response stream. Freeze the duration as soon as actual
      // text or a tool call begins, then ignore the provider's late event.
      const completedAt = Date.now();
      patch.completeMessage(event.message, completedAt);
      thinkingCompleted = true;
      stopItemTimer();
      const holdMs =
        lastWorkingMessage !== DEFAULT_THINKING_CURSOR_LABEL && summaryFirstVisibleAt !== undefined
          ? remainingSummaryCursorMs(summaryFirstVisibleAt, completedAt)
          : 0;
      if (holdMs > 0) {
        holdingSummaryCursor = true;
        renderThinkingCursor(ctx, completedAt);
        summaryHoldTimer = setTimeout(() => showResponding(ctx), holdMs);
      } else {
        showResponding(ctx);
      }
    }

    if (
      thinkingIndex === undefined &&
      ctx.model?.reasoning &&
      (update.type === "text_start" || update.type === "text_delta")
    ) {
      showResponding(ctx);
    }
  });

  const clearStreamState = (ctx: ExtensionContext) => {
    clearSummaryHold();
    stopItemTimer();
    thinkingStartedAt = undefined;
    thinkingIndex = undefined;
    summaryFirstVisibleAt = undefined;
    lastWorkingMessage = undefined;
    if (ctx.mode !== "tui") return;
    ctx.ui.setWorkingMessage();
  };

  pi.on("message_end", (event, ctx) => {
    if (event.message.role !== "assistant") return;
    if (patch && !thinkingCompleted && event.message.content.some(block => block.type === "thinking")) {
      patch.completeMessage(event.message);
    }
    currentAssistant = undefined;
    clearStreamState(ctx);
  });

  pi.on("agent_end", (_event, ctx) => {
    if (patch && currentAssistant && thinkingIndex !== undefined && !thinkingCompleted) {
      patch.completeMessage(currentAssistant);
    }
    currentAssistant = undefined;
    clearStreamState(ctx);
  });

  pi.on("session_shutdown", (_event, ctx) => {
    clearSummaryHold();
    stopItemTimer();
    if (ctx.mode !== "tui") return;
    patch?.dispose();
    patch = undefined;
    ctx.ui.setWorkingMessage();
    ctx.ui.setHiddenThinkingLabel?.();
    if (requestRender) ctx.ui.setWidget(RENDER_BRIDGE_WIDGET, undefined);
    requestRender = undefined;
  });
}

export {
  BUILT_IN_MODEL_BEHAVIORS,
  loadBuiltInModelBehaviors,
  parseModelBehaviorConfig,
  resolveConfiguredThinkingBehavior,
  type ConfiguredThinkingBehavior,
  type ModelBehaviorConfig,
  type ModelBehaviorRule,
  type ModelIdentity,
} from "./model-behaviors.ts";
export {
  configToRenderOptions,
  DEFAULT_THINKING_FOLD_CONFIG,
  getThinkingFoldConfigPath,
  loadThinkingFoldConfig,
  normalizeThinkingFoldConfig,
  saveThinkingFoldConfig,
  THINKING_FOLD_SETTINGS_NAMESPACE,
  type ThinkingFoldConfig,
} from "./config.ts";
export {
  createThinkingCursorLabel,
  createThinkingDisplayMessage,
  DEFAULT_THINKING_CURSOR_LABEL,
  DEFAULT_THINKING_FOLD_OPTIONS,
  extractLatestSummaryHeadline,
  formatStreamingThinkingSeconds,
  formatThinkingSeconds,
  installThinkingFoldPatch,
  resolveThinkingBehavior,
  resolveThinkingDisplayBehavior,
  type ThinkingCompletedBehavior,
  type ThinkingDisplayState,
  type ThinkingFoldMode,
  type ThinkingFoldOptions,
  type ThinkingStreamingBehavior,
  type ThinkingFoldPatchHandle,
  type ThinkingTiming,
} from "./renderer.ts";
