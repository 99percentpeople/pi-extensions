import { execFile } from "node:child_process";
import { stripVTControlCharacters } from "node:util";
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { WORKSPACE_FILES_REQUEST_CHANNEL } from "@99percentpeople/pi-workspace-files";
import type { RemoteExecution } from "../ssh-remote/src/workspace/exec.ts";
import { prepareNative, type NativeLaunch, type TargetOptions } from "./binary.ts";
import type { EventWait } from "./observe.ts";
import { DesktopWorker } from "./worker.ts";

type Remote = Extract<RemoteExecution, { kind: "remote" }>;
type Stream = (chunk: Buffer) => void;
type Request = { action: string; eventWait?: EventWait; [key: string]: unknown };
export interface Target {
  label: string;
  remote: boolean;
  /** Negotiated with the current worker, never inferred from the OS alone. */
  readonly inlineRegion?: boolean;
  readonly windowsEvents?: boolean;
  bindWindowsSession?(id: number | undefined): void;
  close?(): Promise<void>;
  invoke(request: Request, signal: AbortSignal, stream?: Stream): Promise<Buffer>;
}
const maxBytes = 32 * 1024 * 1024;
const timeoutSeconds = 25;

export function cleanError(value: unknown): string {
  const message = value instanceof Error ? value.message : String(value);
  return stripVTControlCharacters(message).replace(/[\x00-\x1f]+/g, " ").trim().slice(0, 500);
}

function local(file: string, mode: "once" | "overlay", input: Buffer, signal: AbortSignal, stream?: Stream, waitMs = 0): Promise<Buffer> {
  return new Promise((resolve, reject) => {
    const child = execFile(file, [mode], {
      signal, timeout: stream ? 0 : timeoutSeconds * 1000 + waitMs, maxBuffer: maxBytes, windowsHide: true, encoding: "buffer",
    }, (error, stdout, stderr) => {
      if (error) reject(new Error(cleanError(stderr.toString()) || error.message));
      else resolve(stdout);
    });
    if (stream) child.stdout?.on("data", stream);
    child.stdin?.on("error", () => {});
    child.stdin?.end(input);
  });
}

async function run(remote: Remote, command: string, input: Buffer, signal: AbortSignal, stream?: Stream, waitMs = 0): Promise<Buffer> {
  const chunks: Buffer[] = [];
  const errors: Buffer[] = [];
  const limit = new AbortController();
  let length = 0;
  const collect = (out: Buffer[], streamChunk?: Stream) => (chunk: Buffer) => {
    length += chunk.length;
    if (length > maxBytes) limit.abort();
    else if (streamChunk) streamChunk(chunk);
    else out.push(chunk);
  };
  try {
    const result = await remote.run(command, {
      input, timeoutSeconds: stream ? undefined : timeoutSeconds + Math.ceil(waitMs / 1000), signal: AbortSignal.any([limit.signal, signal]), captureOutput: false,
      onStdout: collect(chunks, stream), onStderr: collect(errors),
    });
    if (result.exitCode !== 0) throw new Error(cleanError(Buffer.concat(errors).toString()) ||
      "Remote helper failed (" + result.exitCode + ")");
    return Buffer.concat(chunks);
  } finally {
    if (limit.signal.aborted) throw new Error("Desktop result exceeds 32 MiB. Use a smaller region.");
  }
}

async function prepare(remote: Remote | undefined, options: TargetOptions, signal: AbortSignal) {
  const execute = remote ? (command: string, input?: Buffer) => {
    signal.throwIfAborted();
    return run(remote, command, input ?? Buffer.alloc(0), signal, undefined, input ? 95_000 : 0);
  } : undefined;
  let platform: string = process.platform;
  if (remote?.platform === "windows") platform = "win32";
  else if (execute) {
    const os = (await execute("uname -s")).toString().trim();
    platform = os === "Darwin" ? "darwin" : os === "Linux" ? "linux" : "unsupported";
  }
  if (platform !== "win32" && platform !== "linux" && platform !== "darwin") throw new Error("Unsupported desktop platform");
  return prepareNative(execute, options, platform === "win32" ? (remote?.shell === "pwsh" ? "pwsh" : "powershell") : platform, signal);
}

export function createTarget(remote?: Remote, reuse = false, options: TargetOptions = {}): Target {
  const windows = remote ? remote.platform === "windows" : process.platform === "win32";
  let binary: NativeLaunch | undefined;
  let worker: DesktopWorker | undefined;
  let duplex = reuse && (!remote || remote.duplex === true);
  let closed = false;
  let inlineRegion = false;
  let windowsSessionId: number | undefined;
  return {
    windowsEvents: windows,
    bindWindowsSession: windows ? id => {
      if (!id || !Number.isSafeInteger(id) || id < 1 || (windowsSessionId !== undefined && id !== windowsSessionId)) {
        throw new Error("Windows desktop unavailable: missing or changed Windows session ID.");
      }
      windowsSessionId = id;
    } : undefined,
    get inlineRegion() { return !!worker && inlineRegion; },
    async close() {
      closed = true;
      await worker?.close();
    },
    label: remote ? cleanError(remote.target) : "local",
    remote: !!remote,
    async invoke(request, signal, stream) {
      const browser = request.action === "tabs" || request.action === "browserFind";
      const waitMs = request.eventWait?.timeoutMs ?? 0;
      const control = request.action === "dismiss" || request.action === "renew";
      const overlay = request.action === "overlay" || control;
      if ((overlay || request.lease !== undefined) && (typeof request.lease !== "string" || !/^[a-f0-9]{32}$/.test(request.lease))) {
        throw new Error("Invalid indicator ID");
      }
      // Dismissal must work while the worker closes. Recheck after every
      // asynchronous preparation step, especially a first-use download.
      const check = () => {
        signal.throwIfAborted();
        if (closed && !control) throw new Error("Desktop session closed");
      };
      check();
      const native = binary ??= await prepare(remote, options, signal);
      check();
      const payload = Buffer.from(JSON.stringify({ ...request, remote: !!remote, windowsSessionId: browser ? undefined : windowsSessionId })).toString("base64");
      if (duplex && !overlay) {
        if (!worker) {
          const launch = remote ? native.command("serve") : await native.local(signal);
          check();
          worker = new DesktopWorker(launch, signal, remote);
          try {
            const hello = await worker.ready;
            inlineRegion = hello.toString() === "region-v1";
            if (hello.length && !inlineRegion) throw new Error("Invalid desktop worker greeting");
          } catch (error) {
            await worker.close();
            worker = undefined;
            check();
            if (!remote) throw error;
            // A buffering SSH launcher can only use once. No request has
            // crossed the pipe yet, so no input can have been dispatched.
            duplex = false;
          }
        }
        if (worker) {
          let reply: Buffer;
          try { reply = await worker.request(payload, signal, waitMs); }
          catch (error) {
            await worker.close();
            worker = undefined;
            throw new Error(cleanError(error));
          }
          // A complete error frame is a request failure, not a broken pipe.
          if (reply[0] === 0x21) throw new Error(cleanError(reply.subarray(1, 4097).toString()));
          return reply;
        }
      }
      const mode = overlay ? "overlay" : "once";
      const launch = remote ? native.command(mode) : await native.local(signal);
      check();
      const input = Buffer.from(payload + "\n");
      const result = remote ? await run(remote, launch, input, signal, stream, waitMs)
        : await local(launch, mode, input, signal, stream, waitMs);
      signal.throwIfAborted();
      return result;
    },
  };
}

export function resolveTarget(pi: ExtensionAPI, cwd: string, reuse = false, options: TargetOptions = {}): Target {
  const claims: RemoteExecution[] = [];
  pi.events.emit("@99percentpeople/pi-ssh-remote/exec-v1", {
    version: 1, claim: (execution: RemoteExecution) => claims.push(execution),
  });
  if (claims.length > 1) throw new Error("Multiple SSH Remote executors");
  const claim = claims[0];
  if (claim?.kind === "unavailable") throw new Error(claim.reason);
  if (claim?.kind === "remote") return createTarget(claim, reuse, options);
  // Earlier SSH Remote releases already claim file I/O, even during failures.
  // Never operate the local desktop when an incompatible remote is active.
  let claimed = false;
  pi.events.emit(WORKSPACE_FILES_REQUEST_CHANNEL, { version: 1, cwd, claim: () => { claimed = true; } });
  if (claimed) throw new Error("No remote desktop executor. Update SSH Remote to 0.8.0 or newer (exec-v1) and reload Pi. Local desktop access is blocked for this workspace.");
  return createTarget(undefined, reuse, options);
}
