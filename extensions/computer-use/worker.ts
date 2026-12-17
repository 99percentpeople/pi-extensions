import { spawn } from "node:child_process";
import type { RemoteExecution } from "../ssh-remote/src/workspace/exec.ts";
import type { SshRunOptions } from "../ssh-remote/src/transport/client.ts";

type Remote = Extract<RemoteExecution, { kind: "remote" }>;
type Writer = (data?: Buffer) => void;
type Platform = "win32" | "linux" | "darwin";
const maxBytes = 32 * 1024 * 1024;

// The loader consumes exactly one ASCII line. Only trusted helper source goes
// through the loader; all subsequent lines are base64 JSON, never shell code.
function launch(kind: Platform, remote?: Remote) {
  if (kind === "win32") {
    const loader = "$ErrorActionPreference='Stop';try {$s=[Convert]::FromBase64String([Console]::ReadLine());" +
      "& ([ScriptBlock]::Create([Text.Encoding]::UTF8.GetString($s)))}catch{[Console]::Error.WriteLine($_.Exception.Message);exit 1}";
    const file = remote?.shell === "pwsh" ? "pwsh.exe" : "powershell.exe";
    const args = ["-NoLogo", "-NoProfile", "-NonInteractive", "-EncodedCommand", Buffer.from(loader, "utf16le").toString("base64")];
    return { file, args, command: [file, ...args].join(" ") };
  }
  const file = kind === "linux" ? "/usr/bin/python3" : "/bin/sh";
  const flags = kind === "linux" ? ["-I", "-u", "-c"] : ["-c"];
  const loader = kind === "linux"
    ? "import base64,sys;exec(base64.b64decode(sys.stdin.buffer.readline()))"
    : 'IFS= read -r src && exec /usr/bin/swift -e "$(printf %s "$src" | /usr/bin/base64 -D)"';
  return { file, args: [...flags, loader], command: [file, ...flags, `'${loader}'`].join(" ") };
}

function local(file: string, args: string[], options: SshRunOptions) {
  return new Promise<void>((resolve, reject) => {
    const child = spawn(file, args, { windowsHide: true, stdio: "pipe" });
    let force: NodeJS.Timeout | undefined;
    const kill = () => {
      // Let native finally/defer handlers release a held button first.
      child.kill("SIGTERM");
      force ??= setTimeout(() => child.kill("SIGKILL"), 800);
      force.unref();
    };
    options.signal!.addEventListener("abort", kill, { once: true });
    child.on("error", reject);
    child.on("close", () => {
      clearTimeout(force);
      options.signal!.removeEventListener("abort", kill);
      resolve();
    });
    child.stdout.on("data", options.onStdout!);
    child.stderr.on("data", options.onStderr!);
    child.stdin.on("error", kill);
    child.stdin.write(options.input!);
    options.onStdin!(data => {
      if (data === undefined) child.stdin.end();
      else child.stdin.write(data);
    });
  });
}

// One outstanding RPC, including the PI1 0 greeting. No retry after a request
// has been dispatched: a missing response does not imply that input failed.
export class DesktopWorker {
  private readonly stop = new AbortController();
  private readonly done: Promise<void>;
  private write?: Writer;
  private pending?: ReturnType<typeof Promise.withResolvers<Buffer>>;
  private header = "";
  private body?: Buffer;
  private offset = 0;
  private error = "";
  private closed = false;
  readonly ready: Promise<Buffer>;

  constructor(kind: Platform, source: string, signal: AbortSignal, remote?: Remote) {
    const { file, args, command } = launch(kind, remote);
    this.ready = this.receive(signal, kind === "darwin" ? 20_000 : 8_000);
    const options: SshRunOptions = {
      signal: this.stop.signal, captureOutput: false,
      input: Buffer.from(Buffer.from(source).toString("base64") + "\n"),
      onStdin: write => {
        if (this.closed || this.write) write();
        else this.write = write;
      },
      onStdout: chunk => this.push(chunk),
      onStderr: chunk => { this.error = (this.error + chunk.toString("utf8")).slice(-1024); },
    };
    const running = remote ? remote.run(command, options) : local(file, args, options);
    this.done = running.then(() => this.fail(new Error(this.error || "Desktop helper exited")), error => this.fail(error));
  }

  private fail(error: Error) {
    this.closed = true;
    this.pending?.reject(error);
    this.pending = undefined;
    this.body = undefined;
  }

  private push(chunk: Buffer) {
    if (this.closed) return;
    if (!this.body) {
      const newline = chunk.indexOf(10);
      this.header += chunk.subarray(0, newline < 0 ? chunk.length : newline).toString("latin1");
      if (this.header.length <= 24 && newline < 0) return;
      const match = /^PI1 (\d{1,8})\r?$/.exec(this.header);
      if (newline < 0 || !match || Number(match[1]) > maxBytes) {
        void this.close(new Error("Invalid desktop frame or result exceeds 32 MiB"));
        return;
      }
      this.body = Buffer.allocUnsafe(Number(match[1]));
      this.header = "";
      chunk = chunk.subarray(newline + 1);
    }
    if (!this.pending || chunk.length > this.body.length - this.offset) {
      void this.close(new Error("Unexpected desktop response"));
      return;
    }
    this.offset += chunk.copy(this.body, this.offset);
    if (this.offset !== this.body.length) return;
    this.pending.resolve(this.body);
    this.pending = undefined;
    this.offset = 0;
    this.body = undefined;
  }

  private receive(signal: AbortSignal, ms: number) {
    const pending = this.pending = Promise.withResolvers<Buffer>();
    const abort = () => { void this.close(new Error("Desktop request cancelled")); };
    const timeout = setTimeout(() => { void this.close(new Error("Desktop helper timed out")); }, ms);
    signal.addEventListener("abort", abort, { once: true });
    return pending.promise.finally(() => {
      clearTimeout(timeout);
      signal.removeEventListener("abort", abort);
    });
  }

  async request(payload: string, signal: AbortSignal, waitMs = 0) {
    signal.throwIfAborted();
    if (this.closed || !this.write || this.pending) throw new Error("Desktop helper unavailable. Observe again.");
    const response = this.receive(signal, 25_000 + waitMs);
    try { this.write(Buffer.from(payload + "\n")); }
    catch (error) { void this.close(error as Error); }
    return response;
  }

  async close(error = new Error("Desktop helper stopped")) {
    if (!this.closed) {
      const busy = !!this.pending;
      this.fail(error);
      try { this.write?.(); } catch { /* A disconnected pipe is already closing. */ }
      if (busy) this.stop.abort();
    }
    const timer = setTimeout(() => this.stop.abort(), 1200);
    try { await this.done; } finally { clearTimeout(timer); }
  }
}
