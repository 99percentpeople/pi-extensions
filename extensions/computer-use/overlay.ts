import { randomBytes } from "node:crypto";
import { origin, previewPath, type Desktop } from "./coordinates.ts";
import { cleanError, type Target } from "./transport.ts";

export const desktopLost = "Windows desktop unavailable: session locked, disconnected or switched";

interface Visual {
  target: Target;
  lease: string;
  stop: AbortController;
  layout: string;
  preview: boolean;
  done: Promise<void>;
  ready: Promise<void>;
  renewal?: NodeJS.Timeout;
  expiry?: NodeJS.Timeout;
}

// One indicator per control session. Native helpers
// expire the lease independently when Pi or the remote connection disappears.
export class Takeover {
  private active?: Visual;
  private closing = Promise.resolve();

  constructor(private readonly onExit?: (reason: string) => void) {}

  get lease() { return this.active?.lease; }
  get previewing() { return this.active?.preview === true; }

  close(): Promise<void> {
    const current = this.active;
    if (!current) return this.closing;
    this.active = undefined;
    clearTimeout(current.expiry);
    clearInterval(current.renewal);
    this.closing = this.dismiss(current);
    return this.closing;
  }

  private async dismiss(current: Visual) {
    const timer = setTimeout(() => current.stop.abort(), 4000);
    try {
      await current.ready;
      await current.target.invoke({ action: "dismiss", lease: current.lease }, current.stop.signal);
    } catch {
      current.stop.abort();
    } finally {
      await current.done;
      clearTimeout(timer);
    }
  }

  async show(target: Target, d: Desktop, signal: AbortSignal, preview = false): Promise<void> {
    // Native helpers may enumerate displays or serialize dictionary keys in a different order.
    const monitors = d.monitors.map(({ x, y, width, height }) => ({ x, y, width, height }))
      .sort((a, b) => a.x - b.x || a.y - b.y || a.width - b.width || a.height - b.height);
    const layout = JSON.stringify([target.remote, target.label, monitors, preview]);
    if (this.active?.layout === layout) return this.active.ready;
    const start = preview ? origin(d) : d.cursor ?? origin(d);
    await this.close();
    signal.throwIfAborted();
    const stop = new AbortController();
    const ready = Promise.withResolvers<void>();
    const current: Visual = {
      target, lease: randomBytes(16).toString("hex"), stop, layout, preview,
      ready: ready.promise, done: Promise.resolve(),
    };
    this.active = current;
    let initialized = false;
    const timer = setTimeout(() => {
      ready.reject(new Error("Desktop indicator startup timed out"));
      stop.abort();
    }, 10_000);
    const abort = () => { if (this.active === current) void this.close(); };
    signal.addEventListener("abort", abort, { once: true });
    let prefix = "";
    const listen = (chunk: Buffer) => {
      if (this.active !== current || stop.signal.aborted) return;
      prefix = (prefix + chunk.toString("ascii")).slice(-512);
      const lost = prefix.includes("PI-HUD-DESKTOP-LOST");
      if (lost || prefix.includes("PI-HUD-ESC")) {
        this.active = undefined;
        this.closing = current.done;
        const reason = lost ? desktopLost : "Esc";
        if (!initialized) ready.reject(new Error(reason));
        this.onExit?.(reason);
        return;
      }
      if (initialized || !prefix.includes("PI-HUD-READY")) return;
      clearTimeout(timer);
      initialized = true;
      if (preview) {
        current.expiry = setTimeout(abort, 10_000);
        current.expiry.unref();
      } else {
        let pending = false;
        current.renewal = setInterval(async () => {
          if (pending || this.active !== current) return;
          pending = true;
          try {
            await target.invoke({ action: "renew", lease: current.lease }, stop.signal);
          } catch {
            // A transient failure can recover on the next pulse. The native
            // timeout and stream closure still revoke the session.
          } finally { pending = false; }
        }, 12_000);
        current.renewal.unref();
      }
      ready.resolve();
    };
    const request = { action: "overlay", monitors, preview, lease: current.lease, start, path: preview ? previewPath(d) : undefined };
    current.done = target.invoke(request, stop.signal, listen)
      .then(() => { if (!initialized) ready.reject(new Error("Desktop indicator exited before it appeared")); })
      .catch(error => { if (!initialized) ready.reject(new Error(cleanError(error))); })
      .finally(() => {
        clearTimeout(timer);
        clearTimeout(current.expiry);
        clearInterval(current.renewal);
        signal.removeEventListener("abort", abort);
        if (this.active === current) {
          this.active = undefined;
          if (initialized && !preview) this.onExit?.("Indicator disconnected");
        }
      });
    await current.ready;
    signal.throwIfAborted();
  }
}
