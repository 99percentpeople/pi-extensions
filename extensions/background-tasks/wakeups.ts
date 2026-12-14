import {
  VERSION,
  type AgentBeforeSettleEvent,
  type ExtensionAPI,
  type ExtensionContext,
  type TurnEndEvent,
} from "@earendil-works/pi-coding-agent";
import { isFinalTaskStatus, tasks } from "./runtime.ts";
import type { BgTask } from "./types.ts";

const WAKE_TYPE = "background-tasks-completed";
const IDLE_RECHECK_MS = 100;
const MAX_IDLE_RECHECK_MS = 60_000;

// Older hosts report idle during preflight and lack actionable boundaries.
export function supportsTaskWakeups(version = VERSION): boolean {
  const match = /^(\d+)\.(\d+)\.(\d+)(?:\+.*)?$/.exec(version);
  if (!match) return false;
  const major = Number(match[1]);
  return major > 1 || (major === 1 && Number(match[2]) >= 5);
}

/** One-shot, session-local completion receipts. Never reconstructed from snapshots. */
export class TaskWakeups {
  private readonly pending = new Map<string, BgTask>();
  // Only these completions may outlive the active run to start a new turn.
  private readonly wakeRequests = new Set<string>();
  private generation = 0;
  private active = true;
  private runActive = false;
  private paused = false;
  private inputPending = false;
  private lastTurnSucceeded = true;
  private ctx: ExtensionContext | undefined;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private retryUntil = 0;

  constructor(private readonly pi: ExtensionAPI, private allowed: boolean) {}

  get wakeAllowed(): boolean {
    return this.allowed;
  }

  setWakeAllowed(allowed: boolean): void {
    this.allowed = allowed;
    if (!allowed) {
      this.wakeRequests.clear();
      this.clearTimer();
      if (!this.runActive) this.discardNotifications();
    }
  }

  captureGeneration(): number {
    return this.generation;
  }

  reset(active = true): void {
    this.generation++;
    this.active = active;
    this.pending.clear();
    this.wakeRequests.clear();
    this.runActive = false;
    this.paused = false;
    this.inputPending = false;
    this.lastTurnSucceeded = true;
    this.ctx = undefined;
    this.clearTimer();
  }

  track(task: BgTask, ctx: ExtensionContext, wakeAgent: boolean): void {
    const generation = this.generation;
    this.ctx = ctx;
    task.onFinish = () => {
      if (!this.active || generation !== this.generation || tasks.get(task.id) !== task) return;
      const canWake = wakeAgent && this.allowed && !this.paused && !this.inputPending;
      if (!this.runActive && !canWake) return;
      this.pending.set(task.id, task);
      if (canWake) {
        this.wakeRequests.add(task.id);
        this.scheduleIdleCheck();
      }
    };
  }

  acknowledge(details: unknown, generation: number): void {
    if (!this.active || generation !== this.generation || !details || typeof details !== "object") return;
    const result = details as { id?: unknown; status?: unknown; tasks?: unknown };
    if (typeof result.id === "string" && (
      result.status === "completed" || result.status === "failed" || result.status === "stopped"
    )) {
      this.pending.delete(result.id);
      this.wakeRequests.delete(result.id);
    }
    if (Array.isArray(result.tasks)) {
      for (const task of result.tasks) this.acknowledge(task, generation);
    }
    if (!this.wakeRequests.size) this.clearTimer();
  }

  protects(task: BgTask): boolean {
    return this.pending.get(task.id) === task;
  }

  private discardNotifications(keepWakeRequests = false): void {
    for (const [id, task] of this.pending) {
      if (keepWakeRequests && this.wakeRequests.has(id)) continue;
      // Keep the existing inspection window without attaching a message.
      task.retainForNextAgentTurn = true;
      this.pending.delete(id);
    }
    if (!keepWakeRequests) {
      this.wakeRequests.clear();
      this.clearTimer();
    }
  }

  /** A user prompt can be in async auth/input preflight before Pi reports busy. */
  input(ctx: ExtensionContext): void {
    if (!this.active || !ctx.isIdle()) return;
    this.inputPending = true;
    this.clearTimer();
    if (!this.runActive) this.discardNotifications();
  }

  beginRun(ctx: ExtensionContext): void {
    this.discardNotifications();
    this.ctx = ctx;
    this.runActive = true;
    this.inputPending = false;
    this.paused = false;
    this.lastTurnSucceeded = true;
  }

  private queued(ctx: ExtensionContext): boolean {
    return ctx.hasPendingMessages() || ctx.signal?.aborted === true;
  }

  private takeMessage(startingRun = false) {
    if (!this.active || !this.pending.size) return;
    const unread = [...this.pending.values()].filter((task) =>
      tasks.get(task.id) === task && isFinalTaskStatus(task.status));
    this.pending.clear();
    this.wakeRequests.clear();
    this.clearTimer();
    if (!unread.length) return;
    // Only an idle wake still has to pass through before_agent_start cleanup.
    if (startingRun) {
      for (const task of unread) task.retainForNextAgentTurn = true;
    }
    return {
      customType: WAKE_TYPE,
      content: "Background tasks finished:\n" + unread.map((task) =>
        `- ${JSON.stringify(task.name)} (${task.id}): ${task.status}`
        + (task.exitCode === null ? "" : `, exit=${task.exitCode}`)
        + (task.environment ? `, environment=${JSON.stringify(task.environment)}` : ""),
      ).join("\n") + "\nInspect results with bg_status or bg_logs if needed. Continue the pending work without restarting completed tasks.",
      display: true,
      details: { taskIds: unread.map((task) => task.id) },
    };
  }

  turnEnd(event: TurnEndEvent, ctx: ExtensionContext) {
    this.ctx = ctx;
    this.lastTurnSucceeded = event.outcome === "completed"
      && event.message?.role === "assistant"
      && !["length", "error", "aborted"].includes(event.message.stopReason);
    if (!this.lastTurnSucceeded || this.queued(ctx) || event.context?.pendingMessages?.length) return;
    // Only piggyback here on a naturally required next call. At the last
    // response, let retry/compaction finish before considering continuation.
    if (!Array.isArray(event.entries) || (!event.continue && !event.toolResults.length)) return;
    const message = this.takeMessage();
    if (message) return { entries: [...event.entries, { type: "custom_message" as const, ...message }] };
  }

  beforeSettle(event: AgentBeforeSettleEvent, ctx: ExtensionContext) {
    this.ctx = ctx;
    if (event.outcome !== "completed" || !this.lastTurnSucceeded
      || this.queued(ctx) || event.context?.pendingMessages?.length
      || !Array.isArray(event.entries)) return;
    if (!event.continue) {
      if (!this.wakeRequests.size) return;
      this.discardNotifications(true);
    }
    const message = this.takeMessage();
    if (message) return {
      entries: [...event.entries, { type: "custom_message" as const, ...message }],
      continue: true,
    };
  }

  settled(aborted: boolean, ctx: ExtensionContext): void {
    this.ctx = ctx;
    this.runActive = false;
    // Escape or a failed run also cancels any requested wake.
    this.paused = aborted || !this.lastTurnSucceeded;
    this.discardNotifications(!this.paused && !this.inputPending);
    if (!this.paused) this.scheduleIdleCheck();
  }

  scheduleIdleCheck(ctx?: ExtensionContext): void {
    if (ctx) this.ctx = ctx;
    if (!this.active || this.paused || this.inputPending || this.runActive || !this.wakeRequests.size || this.timer) return;
    this.retryUntil = Date.now() + MAX_IDLE_RECHECK_MS;
    this.schedule(0);
  }

  private schedule(delay: number): void {
    this.timer = setTimeout(() => {
      this.timer = undefined;
      const ctx = this.ctx;
      if (!ctx || !this.active || this.paused || this.inputPending || this.runActive || !this.wakeRequests.size) return;
      if (!ctx.isIdle() || this.queued(ctx)) {
        // The SDK has no extension-level idle event for successful manual
        // compaction. Recheck only while a receipt is pending and no run
        // boundary can deliver it; never poll a running background process.
        if (Date.now() < this.retryUntil) this.schedule(IDLE_RECHECK_MS);
        else this.discardNotifications();
        return;
      }
      if (!ctx.model) return this.discardNotifications();
      const message = this.takeMessage(true);
      if (message) {
        // Claim the batch before dispatch so a reentrant callback cannot
        // send these same receipts twice.
        try {
          this.pi.sendMessage(message, { triggerTurn: true, deliverAs: "followUp" });
        } catch {
          // The extension may have been disposed. Never retry an ambiguous
          // dispatch or wake another session.
        }
      }
    }, delay);
    this.timer.unref?.();
  }

  private clearTimer(): void {
    if (this.timer) clearTimeout(this.timer);
    this.timer = undefined;
  }
}
