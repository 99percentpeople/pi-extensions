import { StringEnum } from "@earendil-works/pi-ai";
import {
  keyHint,
  type ExtensionAPI,
  type ExtensionContext,
  type Theme,
} from "@earendil-works/pi-coding-agent";
import { Text, truncateToWidth, type TUI } from "@earendil-works/pi-tui";
import { Type } from "typebox";
import {
  DEFAULT_TODO_CONFIG,
  loadTodoConfig,
  normalizeTodoConfig,
  saveTodoConfig,
  type TodoConfig,
} from "./config.ts";
import { registerTodoSettings } from "./settings.ts";
import {
  MAX_TODO_TASKS,
  TODO_SCHEMA_VERSION,
  TODO_STATE_CUSTOM_TYPE,
  TODO_TOOL_NAME,
  cloneTodoState,
  createEmptyTodoState,
  getTodoTasks,
  needsTodoContextCheckpoint,
  removeCompletedTasks,
  replayTodoState,
  type TodoState,
  type TodoStatus,
  writeTodoSnapshot,
} from "./state.ts";

const WIDGET_KEY = "pi-todo-widget";
const TODO_REMINDER_CUSTOM_TYPE = "pi-todo-reminder";

export interface TodoExtensionDependencies {
  loadConfig?: () => TodoConfig;
  saveConfig?: (config: TodoConfig) => void;
}

interface TodoDisplayTask {
  subject: string;
  status?: TodoStatus;
  displayNumber?: number;
  dependencyNumbers?: number[];
}

const TodoKeySchema = Type.String({
  description:
    "Stable 1-40 character lowercase task key, e.g. inspect-api or write-tests",
  minLength: 1,
  maxLength: 40,
  pattern: "^[a-z0-9][a-z0-9._-]*$",
});

const TodoTaskSchema = Type.Object({
  key: TodoKeySchema,
  subject: Type.Optional(
    Type.String({
      description:
        "Short imperative task subject; required for a new key, omitted to preserve an existing value",
      minLength: 1,
      maxLength: 160,
    }),
  ),
  description: Type.Optional(
    Type.String({
      description:
        "Long-form task description; omitted to preserve, empty string to clear",
      maxLength: 2_000,
    }),
  ),
  // Pi 1.5's published StringEnum uses pi-schema; retain TypeBox inference too.
  status: Type.Optional(
    Type.Unsafe<TodoStatus>(StringEnum(["pending", "in_progress", "completed"] as const, {
      description:
        "Current task status; required for a new key, omitted to preserve an existing value",
    })),
  ),
  dependsOn: Type.Optional(
    Type.Array(Type.String(), {
      description: "Dependency keys; omitted to preserve, empty array to clear",
      maxItems: 20,
    }),
  ),
});

const TodoParamsSchema = Type.Object({
  tasks: Type.Array(TodoTaskSchema, {
    description:
      "Complete authoritative list of tasks to retain; omitted current keys are deleted, existing tasks may omit unchanged fields, and new keys require subject and status",
    maxItems: MAX_TODO_TASKS,
  }),
  baseRevision: Type.Optional(
    Type.Integer({
      description:
        "Revision shown in current todo context; rejects stale writes when provided",
      minimum: 0,
    }),
  ),
});

function formatChange(details: TodoState): string {
  const visible = getTodoTasks(details);
  if (visible.length === 0)
    return `Todo plan cleared (revision ${details.revision}).`;
  const lines = visible.map((task) => {
    const description = task.description ? ` — ${task.description}` : "";
    const deps = task.dependsOn?.length ? ` ← ${task.dependsOn.join(",")}` : "";
    return `[${task.status}] ${task.key}: ${task.subject}${description}${deps}`;
  });
  return `Todo plan revision ${details.revision}:\n${lines.join("\n")}`;
}

function formatTodoReminder(details: TodoState): string {
  const statuses = getTodoTasks(details)
    .map((task) => `${task.key}=${task.status}`)
    .join(", ");
  return `Todo reminder (revision ${details.revision}; current keys/statuses): ${statuses}.\n`
    + "Before the final response, compare actual progress with this plan. "
    + `If task status, order, scope, or dependencies changed, call todo with baseRevision ${details.revision} and include every key to retain. `
    + "Do not call todo only to acknowledge this reminder.";
}

function renderTaskLine(
  task: TodoDisplayTask,
  theme: Theme | undefined,
  showDependencyNumbers: boolean,
): string {
  const number =
    showDependencyNumbers && task.displayNumber !== undefined
      ? ` #${task.displayNumber}`
      : "";
  const dependencies = showDependencyNumbers && task.dependencyNumbers?.length
    ? ` ← ${task.dependencyNumbers.map((dependency) => `#${dependency}`).join(", ")}`
    : "";
  const relationshipText = number + dependencies;
  const relationship = theme && relationshipText
    ? theme.fg("dim", relationshipText)
    : relationshipText;

  if (!task.status) {
    return (theme ? theme.fg("text", task.subject) : task.subject) + relationship;
  }

  const glyph =
    task.status === "completed"
      ? "✓"
      : task.status === "in_progress"
        ? "◐"
        : "○";

  if (!theme) return `${glyph} ${task.subject}${relationship}`;

  const color =
    task.status === "completed"
      ? "success"
      : task.status === "in_progress"
        ? "warning"
        : "muted";
  let subject = theme.fg(
    task.status === "completed" ? "dim" : "text",
    task.subject,
  );
  if (task.status === "completed") subject = theme.strikethrough(subject);
  else if (task.status === "in_progress") subject = theme.bold(subject);
  else if (task.status === "pending") subject = theme.fg("muted", subject);
  return `${theme.fg(color, glyph)} ${subject}${relationship}`;
}

function getCollapsedTodoTasks<T extends TodoDisplayTask>(
  tasks: readonly T[],
  collapsedTaskLimit: number,
): T[] {
  if (tasks.length <= collapsedTaskLimit) return [...tasks];
  if (tasks.every((task) => task.status === "completed")) {
    return tasks.slice(-collapsedTaskLimit);
  }
  const activeIndex = tasks.findIndex((task) => task.status === "in_progress");
  if (activeIndex < 0) return tasks.slice(0, collapsedTaskLimit);
  const start = Math.min(
    Math.max(0, activeIndex - Math.floor(collapsedTaskLimit / 2)),
    tasks.length - collapsedTaskLimit,
  );
  return tasks.slice(start, start + collapsedTaskLimit);
}

function isTodoStatus(value: unknown): value is TodoStatus {
  return (
    value === "pending" || value === "in_progress" || value === "completed"
  );
}

function toDisplayTasks<
  T extends {
    key: string;
    subject: string;
    status?: TodoStatus;
    dependsOn?: string[];
  },
>(tasks: readonly T[]): TodoDisplayTask[] {
  const participatingKeys = new Set<string>();
  for (const task of tasks) {
    if (!task.dependsOn?.length) continue;
    participatingKeys.add(task.key);
    for (const dependency of task.dependsOn) participatingKeys.add(dependency);
  }

  const numberByKey = new Map<string, number>();
  for (const task of tasks) {
    if (participatingKeys.has(task.key))
      numberByKey.set(task.key, numberByKey.size + 1);
  }

  return tasks.map((task) => {
    const displayNumber = numberByKey.get(task.key);
    const dependencyNumbers = task.dependsOn
      ?.map((key) => numberByKey.get(key))
      .filter((number): number is number => number !== undefined);
    return {
      subject: task.subject,
      status: task.status,
      ...(displayNumber !== undefined ? { displayNumber } : {}),
      ...(dependencyNumbers?.length ? { dependencyNumbers } : {}),
    };
  });
}

function resolveDraftTodoTasks(
  rawTasks: unknown,
  state: TodoState,
): TodoDisplayTask[] {
  if (!Array.isArray(rawTasks)) return [];
  const currentTasks = getTodoTasks(state);
  const currentByKey = new Map(currentTasks.map((task) => [task.key, task]));

  const drafts = rawTasks.flatMap((rawTask) => {
    const draft =
      rawTask && typeof rawTask === "object"
        ? (rawTask as {
            key?: unknown;
            subject?: unknown;
            status?: unknown;
            dependsOn?: unknown;
          })
        : {};
    const key = typeof draft.key === "string" ? draft.key.trim() : "";
    const current = key ? currentByKey.get(key) : undefined;
    const streamedSubject =
      typeof draft.subject === "string" ? draft.subject.trim() : "";
    const subject = streamedSubject || current?.subject;
    if (!key || !subject) return [];

    const streamedDependencies = Array.isArray(draft.dependsOn)
      ? draft.dependsOn.filter(
          (dependency): dependency is string => typeof dependency === "string",
        )
      : undefined;
    return [
      {
        key,
        subject,
        status: isTodoStatus(draft.status) ? draft.status : current?.status,
        ...(streamedDependencies !== undefined
          ? { dependsOn: streamedDependencies }
          : current?.dependsOn?.length
            ? { dependsOn: current.dependsOn }
            : {}),
      },
    ];
  });

  return toDisplayTasks(drafts);
}

function renderExpandHint(expanded: boolean, theme: Theme): string {
  return theme.fg("dim", "  (")
    + keyHint("app.tools.expand", expanded ? "to collapse" : "to expand")
    + theme.fg("dim", ")");
}

function renderTodoWidgetForRpc(
  state: TodoState,
  collapsedTaskLimit: number,
  showDependencyNumbers: boolean,
): string[] {
  const tasks = getTodoTasks(state);
  if (tasks.length === 0) return [];
  const completed = tasks.filter((task) => task.status === "completed").length;
  const displayTasks = toDisplayTasks(tasks);
  const displayed = getCollapsedTodoTasks(displayTasks, collapsedTaskLimit);
  const hiddenCount = tasks.length - displayed.length;
  const lines = [
    `Todo ${completed}/${tasks.length} completed · rev ${state.revision}`
      + (hiddenCount > 0 ? ` · ${hiddenCount} more` : ""),
  ];

  lines.push(...displayed.map((task) =>
    renderTaskLine(task, undefined, showDependencyNumbers)
  ));

  return lines;
}

function renderTodoWidget(
  state: TodoState,
  width: number,
  expanded: boolean,
  collapsedTaskLimit: number,
  showDependencyNumbers: boolean,
  theme: Theme,
): string[] {
  const tasks = getTodoTasks(state);
  if (tasks.length === 0) return [];
  const completed = tasks.filter((task) => task.status === "completed").length;
  const displayTasks = toDisplayTasks(tasks);
  const displayed = expanded
    ? displayTasks
    : getCollapsedTodoTasks(displayTasks, collapsedTaskLimit);
  const canExpand = tasks.length > collapsedTaskLimit;
  const hint = canExpand ? renderExpandHint(expanded, theme) : "";
  const lines = [
    theme.fg(
      "accent",
      theme.bold(`Todo ${completed}/${tasks.length} completed`),
    ) +
      theme.fg("dim", ` rev ${state.revision}`) +
      hint,
  ];

  lines.push(...displayed.map((task) =>
    renderTaskLine(task, theme, showDependencyNumbers)
  ));

  return lines.map((line) => truncateToWidth(line, width, "…"));
}

export default function todoExtension(
  pi: ExtensionAPI,
  dependencies: TodoExtensionDependencies = {},
): void {
  let config = normalizeTodoConfig(
    (dependencies.loadConfig ?? loadTodoConfig)(),
  );
  const persistConfig = dependencies.saveConfig ?? saveTodoConfig;
  let state = createEmptyTodoState();
  let uiContext: ExtensionContext | undefined;
  let widgetRegistered = false;
  let widgetTui: TUI | undefined;
  let contextCheckpointNeeded = false;
  let llmCallsSinceReminder = 0;

  const remindersEnabled = () => config.reminderInterval > 0
    && getTodoTasks(state).some((task) => task.status !== "completed");

  const takeReminderForNextCall = () => {
    if (!remindersEnabled() || llmCallsSinceReminder + 1 < config.reminderInterval) return;
    // The upcoming call carries the reminder and should leave the count at zero.
    llmCallsSinceReminder = -1;
    return {
      customType: TODO_REMINDER_CUSTOM_TYPE,
      content: formatTodoReminder(state),
      display: false,
    };
  };

  const clearWidget = (): void => {
    if (widgetRegistered && uiContext?.hasUI) {
      try {
        uiContext.ui.setWidget(WIDGET_KEY, undefined);
      } catch {}
    }
    widgetRegistered = false;
    widgetTui = undefined;
  };

  const updateWidget = (ctx?: ExtensionContext): void => {
    if (ctx) uiContext = ctx;
    if (!uiContext?.hasUI) return;
    if (getTodoTasks(state).length === 0) {
      clearWidget();
      return;
    }
    if (uiContext.mode === "rpc") {
      uiContext.ui.setWidget(
        WIDGET_KEY,
        renderTodoWidgetForRpc(
          state,
          config.collapsedTaskLimit,
          config.showDependencyNumbers,
        ),
        { placement: "aboveEditor" },
      );
      widgetRegistered = true;
      widgetTui = undefined;
      return;
    }
    if (uiContext.mode !== "tui") return;
    if (!widgetRegistered) {
      uiContext.ui.setWidget(
        WIDGET_KEY,
        (tui: TUI, theme: Theme) => {
          widgetTui = tui;
          return {
            render: (width: number) =>
              renderTodoWidget(
                state,
                width,
                uiContext?.ui.getToolsExpanded() ?? false,
                config.collapsedTaskLimit,
                config.showDependencyNumbers,
                theme,
              ),
            invalidate: () => {},
            dispose: () => {
              if (widgetTui === tui) widgetTui = undefined;
            },
          };
        },
        { placement: "aboveEditor" },
      );
      widgetRegistered = true;
    } else {
      widgetTui?.requestRender();
    }
  };

  registerTodoSettings(pi, {
    getConfig: () => config,
    updateConfig: (next, ctx) => {
      const previousReminderInterval = config.reminderInterval;
      config = normalizeTodoConfig(next);
      if (config.reminderInterval !== previousReminderInterval) {
        llmCallsSinceReminder = 0;
      }
      try {
        persistConfig(config);
      } catch (error) {
        ctx.ui.notify(
          `Failed to save Todo settings: ${error instanceof Error ? error.message : String(error)}`,
          "error",
        );
      }
      updateWidget(ctx);
    },
  });

  pi.registerTool({
    name: TODO_TOOL_NAME,
    label: "Todo",
    description: `Maintain the task plan with one atomic update. Every call replaces the task list: include each key to keep, and omit a key to delete it. Existing tasks may omit unchanged fields; new tasks require subject and status. Up to ${MAX_TODO_TASKS} tasks; an empty list clears the plan.`,
    promptSnippet: "Maintain the task plan with one atomic update",
    promptGuidelines: [
      "When a task needs a plan of 3+ steps, define it yourself and call todo before beginning implementation or other substantive work.",
      "Each todo call replaces the task list. Include every key to keep; omitted keys are deleted.",
      "Keep keys stable. Existing tasks may omit unchanged fields; new tasks require subject and status. Include baseRevision when available.",
      "Use dependsOn only for real prerequisites; dependencies must be completed before a task starts or completes.",
      "Mark work completed only after implementation and verification succeed. Completed tasks are removed next turn unless they still block unfinished work.",
      "While a todo plan exists, update todo immediately when task status, order, scope, or dependencies change, and reconcile actual progress before the final response. Do not issue a no-op todo call only to acknowledge a reminder.",
    ],
    parameters: TodoParamsSchema,
    executionMode: "sequential",

    async execute(_toolCallId, params, signal, _onUpdate, ctx) {
      if (signal?.aborted)
        throw signal.reason instanceof Error
          ? signal.reason
          : new Error("Todo update cancelled");
      const details = writeTodoSnapshot(state, params);
      state = cloneTodoState(details);
      llmCallsSinceReminder = 0;
      updateWidget(ctx);
      return {
        content: [{ type: "text", text: formatChange(details) }],
        details,
      };
    },

    renderCall(args, theme, context) {
      const text =
        (context.lastComponent as Text | undefined) ?? new Text("", 0, 0);
      const tasks = resolveDraftTodoTasks(args.tasks, state);
      const hasTaskList = Array.isArray(args.tasks);
      const count = hasTaskList ? args.tasks.length : 0;
      const canExpand = tasks.length > config.collapsedTaskLimit;
      const displayed = context.expanded
        ? tasks
        : getCollapsedTodoTasks(tasks, config.collapsedTaskLimit);
      const hint = canExpand ? renderExpandHint(context.expanded, theme) : "";
      const summary = hasTaskList
        ? theme.fg("accent", `${count} task${count === 1 ? "" : "s"}`)
        : "";
      const lines = [
        [theme.fg("toolTitle", theme.bold("todo")), summary]
          .filter(Boolean)
          .join(" ") + hint,
      ];
      if (displayed.length > 0) {
        lines.push(...displayed.map((task) =>
          renderTaskLine(task, theme, config.showDependencyNumbers)
        ));
      }
      text.setText(lines.join("\n"));
      return text;
    },

    renderResult(result, { isPartial }, theme, context) {
      const text =
        (context.lastComponent as Text | undefined) ?? new Text("", 0, 0);
      if (isPartial) {
        text.setText(theme.fg("warning", "Validating todo plan..."));
        return text;
      }
      if (!result.details) {
        const output = result.content
          .filter(
            (item): item is { type: "text"; text: string } =>
              item.type === "text",
          )
          .map((item) => item.text)
          .join("\n");
        text.setText(
          output
            ? theme.fg(context.isError ? "error" : "toolOutput", output)
            : "",
        );
        return text;
      }
      // The completed call remains visible above this result and already contains
      // the final task list. Keep successful results empty to avoid rendering it twice.
      text.setText("");
      return text;
    },
  });

  const restore = (ctx: ExtensionContext): void => {
    clearWidget();
    const branch = [...ctx.sessionManager.getBranch()];
    state = replayTodoState({ sessionManager: { getBranch: () => branch } });
    contextCheckpointNeeded = needsTodoContextCheckpoint(branch);
    llmCallsSinceReminder = 0;
    uiContext = ctx;
    updateWidget(ctx);
  };

  pi.on("session_start", async (_event, ctx) => restore(ctx));
  pi.on("session_tree", async (_event, ctx) => restore(ctx));
  pi.on("turn_start", () => {
    llmCallsSinceReminder = remindersEnabled()
      ? Math.min(config.reminderInterval, llmCallsSinceReminder + 1)
      : 0;
  });
  // The actionable boundary commits drafts after all tool results and before
  // the next request. Old Pi hosts only notify; don't send a transient fallback.
  pi.on("turn_end", (event, ctx) => {
    if (!Array.isArray(event.entries) || event.outcome !== "completed") return;
    if (!event.continue && event.toolResults.length === 0 && !ctx.hasPendingMessages()) return;
    const reminder = takeReminderForNextCall();
    if (reminder) {
      return { entries: [...event.entries, { type: "custom_message", ...reminder }] };
    }
  });
  pi.on("session_compact", async (event, ctx) => {
    const checkpoint = cloneTodoState(state);
    pi.appendEntry(TODO_STATE_CUSTOM_TYPE, checkpoint);
    if (event.willRetry || ctx.hasPendingMessages()) {
      contextCheckpointNeeded = false;
      llmCallsSinceReminder = 0;
      pi.sendMessage(
        {
          customType: TODO_STATE_CUSTOM_TYPE,
          content: formatChange(checkpoint),
          display: false,
          details: checkpoint,
        },
        { deliverAs: "steer" },
      );
    } else {
      contextCheckpointNeeded = true;
    }
  });
  pi.on("session_shutdown", async () => {
    clearWidget();
    uiContext = undefined;
    contextCheckpointNeeded = false;
    llmCallsSinceReminder = 0;
  });

  pi.on("before_agent_start", async () => {
    const details = removeCompletedTasks(state);
    if (details) {
      state = cloneTodoState(details);
      updateWidget();
    }
    if (!details && !contextCheckpointNeeded) {
      const message = takeReminderForNextCall();
      if (message) return { message };
      return;
    }

    contextCheckpointNeeded = false;
    llmCallsSinceReminder = 0;
    const checkpoint = details ?? cloneTodoState(state);
    return {
      message: {
        customType: TODO_STATE_CUSTOM_TYPE,
        content: formatChange(checkpoint),
        display: false,
        details: checkpoint,
      },
    };
  });
}

export {
  DEFAULT_TODO_CONFIG,
  getTodoConfigPath,
  loadTodoConfig,
  normalizeTodoConfig,
  saveTodoConfig,
  TODO_COLLAPSED_TASK_LIMIT_MAX,
  TODO_COLLAPSED_TASK_LIMIT_MIN,
  TODO_COLLAPSED_TASK_LIMIT_PRESETS,
  TODO_REMINDER_INTERVAL_MAX,
  TODO_REMINDER_INTERVAL_MIN,
  TODO_REMINDER_INTERVAL_PRESETS,
  TODO_SETTINGS_NAMESPACE,
  type TodoConfig,
} from "./config.ts";
export { registerTodoSettings } from "./settings.ts";
export { TODO_SCHEMA_VERSION };
