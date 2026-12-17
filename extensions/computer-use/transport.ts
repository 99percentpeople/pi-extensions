import { execFile } from "node:child_process";
import { DesktopWorker } from "./worker.ts";
import type { EventWait } from "./observe.ts";
import { mkdir, readFile, utimes } from "node:fs/promises";
import { stripVTControlCharacters } from "node:util";
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import { WORKSPACE_FILES_REQUEST_CHANNEL } from "@99percentpeople/pi-workspace-files";
import type { RemoteExecution } from "../ssh-remote/src/workspace/exec.ts";

type Remote = Extract<RemoteExecution, { kind: "remote" }>;
type Platform = "win32" | "linux" | "darwin";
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

function local(file: string, args: string[], input: Buffer, signal: AbortSignal, stream?: Stream, waitMs = 0): Promise<Buffer> {
  return new Promise((resolve, reject) => {
    const child = execFile(file, args, {
      signal, timeout: stream ? 0 : timeoutSeconds * 1000 + waitMs, maxBuffer: maxBytes, windowsHide: true, encoding: "buffer",
    }, (error, stdout, stderr) => {
      if (error) reject(new Error(cleanError(stderr.toString()) || error.message));
      else resolve(stdout);
    });
    if (stream) child.stdout?.on("data", stream);
    // Missing runtimes and early exits can close the pipe before the script is consumed.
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

async function platform(remote: Remote | undefined, signal: AbortSignal): Promise<Platform> {
  if (!remote) {
    if (process.platform === "linux" || process.platform === "darwin" || process.platform === "win32") return process.platform;
  } else if (remote.platform === "windows") return "win32";
  else {
    const os = (await run(remote, "uname -s", Buffer.alloc(0), signal)).toString().trim();
    if (os === "Darwin") return "darwin";
    if (os === "Linux") return "linux";
  }
  throw new Error("Unsupported desktop platform");
}

const assets = { win32: "windows.ps1", linux: "linux.py", darwin: "macos.swift", browser: "dom.cjs" };

export function createTarget(remote?: Remote, reuse = false): Target {
  const windows = remote ? remote.platform === "windows" : process.platform === "win32";
  let system: Platform | undefined;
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
      signal.throwIfAborted();
      const browser = request.action === "tabs" || request.action === "dom";
      const waitMs = request.eventWait?.timeoutMs ?? 0;
      const kind = browser ? "browser" : (system ??= await platform(remote, signal));
      const visual = request.action === "overlay";
      const control = request.action === "dismiss" || request.action === "renew";
      if (visual || control || request.lease !== undefined) {
        if (typeof request.lease !== "string" || !/^[a-f0-9]{32}$/.test(request.lease)) throw new Error("Invalid indicator ID");
        if (control && !windows) {
          const dir = "/tmp/pi-computer-" + request.lease;
          const renew = request.action === "renew";
          if (remote) return run(remote, renew ? "touch -c " + dir : "mkdir " + dir + "/stop", Buffer.alloc(0), signal);
          if (renew) await utimes(dir, new Date(), new Date());
          else await mkdir(dir + "/stop");
          return Buffer.alloc(0);
        }
      }
      const payload = Buffer.from(JSON.stringify({ ...request, remote: !!remote, windowsSessionId: browser ? undefined : windowsSessionId })).toString("base64");
      const persistent = duplex && !visual && !control && kind !== "browser";
      if (!visual && !control && closed) throw new Error("Desktop session closed");
      const filename = (visual || control ? "overlay-" : "") + assets[kind];
      const sourceCode = async () => {
        const source = await readFile(new URL("./helpers/" + filename, import.meta.url), "utf8");
        if (kind === "win32" && !control) {
          const guard = await readFile(new URL("./helpers/session-windows.cs", import.meta.url), "utf8");
          return source.replace("// __SESSION_GUARD__", () => guard);
        }
        if (kind !== "linux" || !(persistent || (request.action === "screenshot" && request.lease))) return source;
        return await readFile(new URL("./helpers/capture-linux.py", import.meta.url), "utf8") + "\n" + source;
      };
      if (persistent) {
        if (!worker) {
          const bootstrap = (await sourceCode()).replace("__REQUEST__", Buffer.from('{"action":"serve","features":true}').toString("base64"));
          signal.throwIfAborted();
          if (closed) throw new Error("Desktop session closed");
          worker = new DesktopWorker(kind, bootstrap, signal, remote);
          try {
            const hello = await worker.ready;
            inlineRegion = hello.toString() === "region-v1";
            if (hello.length && !inlineRegion) throw new Error("Invalid desktop worker greeting");
          } catch (error) {
            await worker.close();
            worker = undefined;
            signal.throwIfAborted();
            if (!remote || closed) throw error;
            // Some shell launchers buffer stdin until EOF. No desktop request
            // has been sent yet, so a one-shot launch remains safe here.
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
          // Successful replies always start with a JSON object or PNG signature.
          if (reply[0] === 0x21) throw new Error(cleanError(reply.subarray(1, 4097).toString()));
          return reply;
        }
      }
      const source = await sourceCode();
      const input = Buffer.from(source.replace("__REQUEST__", payload));
      let file: string;
      let args: string[];
      if (windows && (!browser || remote)) {
        file = remote?.shell === "pwsh" ? "pwsh.exe" : "powershell.exe";
        const loader = "$ErrorActionPreference='Stop';[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false);" +
          "$src=[Console]::In.ReadToEnd();" + (browser
            ? "$src | node.exe --input-type=commonjs -; exit $LASTEXITCODE"
            : "try { & ([ScriptBlock]::Create($src)) } catch { [Console]::Error.WriteLine($_.Exception.Message);exit 1 }");
        args = ["-NoLogo", "-NoProfile", "-NonInteractive", "-EncodedCommand", Buffer.from(loader, "utf16le").toString("base64")];
      } else if (browser) {
        file = remote || process.versions.bun ? "node" : process.execPath;
        args = ["--input-type=commonjs", "-"];
      } else if (kind === "darwin") {
        file = "/usr/bin/swift";
        args = ["-"];
      } else {
        file = "/usr/bin/python3";
        args = ["-I", "-"];
      }
      // argv is constant except the fixed loader and validated session IDs. All
      // model input is JSON carried inside stdin, never a shell argument.
      signal.throwIfAborted();
      const output = remote
        ? await run(remote, [file, ...args].join(" "), input, signal, stream, waitMs)
        : await local(file, args, input, signal, stream, waitMs);
      signal.throwIfAborted();
      return output;
    },
  };
}

export function resolveTarget(pi: ExtensionAPI, cwd: string, reuse = false): Target {
  const claims: RemoteExecution[] = [];
  pi.events.emit("@99percentpeople/pi-ssh-remote/exec-v1", {
    version: 1, claim: (execution: RemoteExecution) => claims.push(execution),
  });
  if (claims.length > 1) throw new Error("Multiple SSH Remote executors");
  const claim = claims[0];
  if (claim?.kind === "unavailable") throw new Error(claim.reason);
  if (claim?.kind === "remote") return createTarget(claim, reuse);
  // Earlier SSH Remote releases already claim file I/O, even during failures.
  // Never operate the local desktop when an incompatible remote is active.
  let claimed = false;
  pi.events.emit(WORKSPACE_FILES_REQUEST_CHANNEL, { version: 1, cwd, claim: () => { claimed = true; } });
  if (claimed) throw new Error("No remote desktop executor. Update SSH Remote to 0.8.0 or newer (exec-v1) and reload Pi. Local desktop access is blocked for this workspace.");
  return createTarget(undefined, reuse);
}
