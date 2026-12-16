import { setTimeout as delay } from "node:timers/promises";
import {
  SshPasswordCancelledError,
  SshPasswordFailedError,
} from "../transport/password-resolver.ts";
import { RemoteCommandError } from "../transport/rsh.ts";
import type { SshExecutor, SshRunResult } from "../transport/client.ts";
import { checkRemoteShellChannel } from "./channel-check.ts";
import { UnixBashAdapter } from "./unix.ts";
import type {
  RemoteAdapter,
  RemoteShell,
  RemoteWorkspace,
  SelectRemoteAdapterOptions,
} from "./types.ts";
import { buildPowerShellInvocation, WindowsPowerShellAdapter } from "./windows.ts";

export interface SelectedRemote {
  adapter: RemoteAdapter;
  workspace: RemoteWorkspace;
  /** Non-fatal notices, for example a shell fallback after a failed probe. */
  warnings?: string[];
}

function createAdapter(
  executor: SshExecutor,
  shell: RemoteShell,
  localPlatform: NodeJS.Platform,
): UnixBashAdapter | WindowsPowerShellAdapter {
  return shell === "bash" || shell === "zsh" || shell === "sh"
    ? new UnixBashAdapter(executor, localPlatform, shell)
    : new WindowsPowerShellAdapter(executor, shell, localPlatform);
}

/**
 * Probe whether a command exists on the remote host.
 *
 * The POSIX probe always answers ok/no when `sh` exists (exit 0 in both
 * cases). An empty stdout with a non-zero exit means the probe itself could
 * not run, which is how a Windows host without `sh` behaves; we then re-ask
 * through PowerShell. Returns `undefined` when neither probe can run.
 */
async function remoteCommandExists(
  executor: SshExecutor,
  command: string,
  signal?: AbortSignal,
): Promise<boolean | undefined> {
  const shProbe = await runProbe(
    executor,
    `sh -c 'command -v ${command} >/dev/null 2>&1 && printf ok || printf no'`,
    { signal, allowUnknownExit255: true },
  );
  if (shProbe?.exitCode === 0) {
    return shProbe.stdout.toString("utf8").trim() === "ok";
  }
  // The probe did not run because sh is unavailable (normally Windows).
  // Terminal transport/authentication failures were already rethrown. Ask
  // PowerShell; its absence on Unix yields undefined.
  const psProbe = await runProbe(
    executor,
    buildPowerShellInvocation(
      "powershell",
      `if (Get-Command '${command}' -ErrorAction SilentlyContinue) { Write-Output ok }`,
    ),
    { signal },
  );
  if (psProbe?.exitCode === 0) {
    return psProbe.stdout.toString("utf8").trim() === "ok";
  }
  return undefined;
}

const SSH_AUTHENTICATION_FAILURE =
  /authentication (?:failed|failure)|all configured authentication methods failed|no supported authentication methods|unable to authenticate/i;
const SSH_CONNECTION_FAILURE =
  /connection (?:refused|reset|closed|timed out)|no route to host|network is unreachable|could not resolve hostname|name or service not known|host key verification failed|remote host identification has changed|kex_exchange_identification|ssh_exchange_identification|ECONNREFUSED|ECONNRESET|ETIMEDOUT|ENETUNREACH|EHOSTUNREACH|ENOTFOUND/i;
const SSH_TRANSPORT_ERROR_CODES = new Set([
  "ECONNREFUSED",
  "ECONNRESET",
  "ETIMEDOUT",
  "ENETUNREACH",
  "EHOSTUNREACH",
  "ENOTFOUND",
]);

/** A connection/authentication failure, rather than a missing remote shell. */
class FatalSshProbeError extends Error {
  constructor(message: string, cause?: unknown) {
    super(message, cause === undefined ? undefined : { cause });
    this.name = "FatalSshProbeError";
  }
}

function compactFailureText(value: string, maxLength = 360): string {
  const uniqueLines: string[] = [];
  for (const line of value.split(/\r?\n/)) {
    const normalized = line.replace(/\s+/g, " ").trim();
    if (normalized && !uniqueLines.includes(normalized)) uniqueLines.push(normalized);
  }
  const compact = uniqueLines.join(" ");
  return compact.length > maxLength ? `${compact.slice(0, maxLength)}…` : compact;
}

function isRunResult(value: unknown): value is SshRunResult {
  if (!value || typeof value !== "object") return false;
  const candidate = value as Partial<SshRunResult>;
  return (typeof candidate.exitCode === "number" || candidate.exitCode === null)
    && Buffer.isBuffer(candidate.stdout)
    && Buffer.isBuffer(candidate.stderr);
}

function rawProbeFailure(value: unknown): {
  message: string;
  detail: string;
  exitCode?: number | null;
} {
  if (isRunResult(value)) {
    const stderr = value.stderr.toString("utf8").trim();
    const stdout = value.stdout.toString("utf8").trim();
    const detail = compactFailureText(stderr || stdout);
    return {
      message: `SSH command failed (${value.exitCode ?? "signal"})${detail ? `: ${detail}` : ""}`,
      detail,
      exitCode: value.exitCode,
    };
  }
  const message = compactFailureText(
    value instanceof Error ? value.message : String(value),
  );
  const status = /(?:SSH|Remote) command failed \((\d+|signal)\)/i.exec(message)?.[1];
  return {
    message,
    detail: message.replace(/^(?:SSH|Remote) command failed \([^)]*\):?\s*/i, ""),
    exitCode: status === undefined
      ? undefined
      : status === "signal"
        ? null
        : Number(status),
  };
}

interface FatalProbeOptions {
  channel?: boolean;
  /**
   * A remote Windows launcher can return 255 when the probed POSIX shell is
   * missing. Permit only an otherwise-unclassified 255 where that absence is
   * expected; authentication and recognizable transport failures still win.
   */
  allowUnknownExit255?: boolean;
}

function channelReason(detail: string): string {
  return compactFailureText(detail.replace(/^error:\s*/i, ""), 200);
}

// Only classify failures during discovery. An external launcher can return
// any remote exit code, including 255, for an ordinary command.
function channelProbeFailure(value: unknown): Error | undefined {
  if (isRunResult(value) && value.exitCode === 0) return undefined;
  const { detail, exitCode } = rawProbeFailure(value);
  const reason = channelReason(detail);
  if (value instanceof Error) {
    if (/^(?:aborted|cancelled)$/i.test(value.message)) return value;
    const timeout = /^timeout:([\d.]+)$/.exec(value.message);
    if (timeout) return new Error(`Channel probe timed out after ${timeout[1]} seconds.`, { cause: value });
    if ("code" in value && (value.code === "ENOENT" || value.code === "EACCES")) {
      const path = "path" in value ? `: ${value.path}` : "";
      const message = value.code === "ENOENT" ? "Launcher not found" : "Cannot execute launcher";
      return new Error(message + path, { cause: value });
    }
  }
  if (
    exitCode === null || SSH_CONNECTION_FAILURE.test(reason) || SSH_AUTHENTICATION_FAILURE.test(reason)
    || /\bunknown (?:paired )?(?:device|peer|host|target)\b|(?:^|\s)(?:offline|not paired|not connected)\b/i.test(reason)
    || /^permission denied\b/i.test(reason)
  ) {
    return new Error(reason || "Channel closed during connection.", { cause: value });
  }
  return undefined;
}

/**
 * Convert terminal SSH failures into one concise error. Probe-language
 * failures deliberately return undefined so another supported shell can be
 * attempted.
 */
function fatalProbeFailure(
  value: unknown,
  options: FatalProbeOptions = {},
): Error | undefined {
  if (options.channel) return channelProbeFailure(value);
  if (value instanceof RemoteCommandError) return undefined;
  if (value instanceof FatalSshProbeError) return value;
  if (value instanceof SshPasswordCancelledError || value instanceof SshPasswordFailedError) {
    return value;
  }

  const { message, detail, exitCode } = rawProbeFailure(value);
  const sourceError = value instanceof Error ? value : undefined;
  const ssh255 = exitCode === 255 || /SSH command failed \(255\)/i.test(message);
  const connectionErrorName = sourceError?.name === "Ssh2ConnectionError";
  const code = sourceError && "code" in sourceError
    ? String((sourceError as Error & { code?: unknown }).code ?? "")
    : "";
  const unstructuredFailure = exitCode === undefined;
  const transportCode = SSH_TRANSPORT_ERROR_CODES.has(code.toUpperCase());
  const authenticationText = SSH_AUTHENTICATION_FAILURE.test(message);
  const permissionDenied = /permission denied/i.test(message);

  if (/password authentication was cancelled|authentication .* cancelled/i.test(message)) {
    return sourceError ?? new FatalSshProbeError(message);
  }
  if (
    authenticationText
    || (permissionDenied && (ssh255 || connectionErrorName || unstructuredFailure))
  ) {
    return new FatalSshProbeError(
      `SSH authentication failed${detail ? `: ${detail}` : ""}`,
      value,
    );
  }
  if (/connection timed out during banner exchange/i.test(message)) {
    return new FatalSshProbeError(
      "SSH connection timed out during banner exchange. Check the configured host, port, proxy settings, and sshd.",
      value,
    );
  }
  const timeout = /(?:^|\b)timeout:(\d+(?:\.\d+)?)\b/i.exec(message);
  if (timeout && (unstructuredFailure || ssh255 || connectionErrorName)) {
    return new FatalSshProbeError(
      `SSH connection probe timed out after ${timeout[1]} seconds. Check the configured host, port, proxy settings, and sshd.`,
      value,
    );
  }
  if (/^(?:aborted|cancelled)$/i.test(message)) {
    return sourceError ?? new FatalSshProbeError(message);
  }
  const connectionText = SSH_CONNECTION_FAILURE.test(message);
  const terminalSsh255 = ssh255 && (!options.allowUnknownExit255 || connectionText);
  if (
    connectionErrorName
    || terminalSsh255
    || exitCode === null
    || transportCode
    || (unstructuredFailure && connectionText)
  ) {
    return new FatalSshProbeError(
      `SSH connection failed${detail ? `: ${detail}` : ""}`,
      value,
    );
  }
  if (code === "ENOENT" || code === "EACCES") {
    return new FatalSshProbeError(
      `SSH transport could not start${detail ? `: ${detail}` : ""}`,
      value,
    );
  }
  return undefined;
}

function throwIfFatalProbeFailure(
  value: unknown,
  options?: FatalProbeOptions,
): void {
  const fatal = fatalProbeFailure(value, options);
  if (fatal) throw fatal;
}

/** Classify a runtime SSH transport/authentication failure without throwing. */
export function classifySshTransportFailure(value: unknown): Error | undefined {
  return fatalProbeFailure(value);
}

/** Apply the same transport checks to a failed exit and a thrown probe error. */
async function runProbe(
  executor: SshExecutor,
  command: string,
  options: { signal?: AbortSignal; allowUnknownExit255?: boolean },
): Promise<SshRunResult | undefined> {
  const check = { channel: executor.transport === "rsh", allowUnknownExit255: options.allowUnknownExit255 };
  let result: SshRunResult;
  try {
    result = await executor.run(command, { timeoutSeconds: 10, signal: options.signal });
  } catch (error) {
    throwIfFatalProbeFailure(error, check);
    // Channel run() returns a status for remote command failures. A thrown
    // launch error here happened before any shell could be identified.
    if (check.channel && !(error instanceof RemoteCommandError)) {
      throw new Error(channelReason(rawProbeFailure(error).detail) || "Could not start the channel.", { cause: error });
    }
    return undefined;
  }
  if (result.exitCode !== 0) throwIfFatalProbeFailure(result, check);
  return result;
}

interface RemoteHostProbe {
  /**
   * "unix" when the POSIX probe answered, "windows" when it could not run
   * (no `sh` on the host), and "unknown" when output was inconclusive.
   * Terminal transport/authentication failures are thrown instead.
   */
  kind: "unix" | "windows" | "unknown";
  /** Login shell basename for Unix hosts ("" when unknown). */
  loginShell: string;
}

/**
 * Classify the remote host and detect the login shell in a single round
 * trip. Runs through `sh -c` so it works regardless of the remote default
 * shell syntax.
 *
 * The login shell comes from `getent passwd`; on systems without `getent`
 * (Alpine, busybox) the probe falls back to the `sh` symlink target, which
 * is the POSIX baseline shell rather than the interactive login shell. A
 * Windows host without `sh` cannot run the probe (empty stdout, non-zero
 * exit) and is reported as "windows".
 */
async function probeRemoteHost(executor: SshExecutor, signal?: AbortSignal): Promise<RemoteHostProbe> {
  const unknown = { kind: "unknown", loginShell: "" } as const;
  const result = await runProbe(
    executor,
    `sh -c 'p=$(getent passwd "$(id -un)" 2>/dev/null | cut -d: -f7); `
      + `[ -n "$p" ] || p=$(readlink -f /bin/sh 2>/dev/null); `
      + `n="\${p##*/}"; printf "unix:%s" "$n"'`,
    { signal, allowUnknownExit255: true },
  );
  if (!result) return unknown;
  const text = result.stdout.toString("utf8").replace(/\r/g, "").trim();
  const match = /^unix:([^:]*)$/.exec(text);
  if (result.exitCode === 0 && match) {
    return { kind: "unix", loginShell: match[1] };
  }
  if (result.exitCode !== 0 && text === "") {
    // The probe could not run: no sh on this host (Windows). Connection and
    // authentication failures were classified before output parsing.
    return { kind: "windows", loginShell: "" };
  }
  return unknown;
}

/**
 * A Windows channel can resolve sh to an MSYS installation that stalls on
 * piped input. Give fast POSIX hosts a single probe. If it is still pending,
 * only a positive native Windows response can supersede it.
 */
async function probeChannelHost(executor: SshExecutor, signal?: AbortSignal): Promise<RemoteHostProbe> {
  const stop = new AbortController();
  const probeSignal = signal ? AbortSignal.any([signal, stop.signal]) : stop.signal;
  const posix = probeRemoteHost(executor, probeSignal);
  const windows = async (): Promise<RemoteHostProbe> => {
    try {
      await delay(750, undefined, { signal: probeSignal });
      const result = await executor.run(
        buildPowerShellInvocation(
          "powershell",
          "if ([Environment]::OSVersion.Platform -eq [PlatformID]::Win32NT) { Write-Output PI_WINDOWS }",
        ),
        { timeoutSeconds: 10, signal: probeSignal },
      );
      if (result.exitCode === 0 && result.stdout.toString("utf8").trim() === "PI_WINDOWS") {
        return { kind: "windows", loginShell: "" };
      }
    } catch {
      // Missing PowerShell or a cancelled secondary probe leaves sh in charge.
    }
    return posix;
  };
  try {
    return await Promise.race([posix, windows()]);
  } finally {
    stop.abort();
  }
}

async function shellCandidates(
  executor: SshExecutor,
  options: SelectRemoteAdapterOptions,
  warnings: string[],
): Promise<RemoteShell[]> {
  if (options.expectedShell) return [options.expectedShell];
  const preference = options.preference ?? "auto";
  if (preference === "auto") {
    const probe = executor.transport === "rsh"
      ? await probeChannelHost(executor, options.signal)
      : await probeRemoteHost(executor, options.signal);
    if (probe.kind === "unix") {
      return probe.loginShell === "zsh" ? ["zsh", "bash", "sh"] : ["bash", "sh"];
    }
    if (probe.kind === "windows") {
      return ["pwsh", "powershell"];
    }
    // Only an inconclusive probe needs candidates for both platforms.
    return ["bash", "sh", "pwsh", "powershell"];
  }

  // Explicit preference: probe existence, fall back, and warn. An unknown
  // probe result (no sh on Windows) leaves the preference in charge; the
  // inspectWorkspace probe below validates it for real.
  if (preference === "zsh" || preference === "bash") {
    const exists = await remoteCommandExists(executor, preference, options.signal);
    if (exists === false) {
      warnings.push(
        `The remote host does not provide ${preference}; falling back to sh`,
      );
      return ["sh"];
    }
    return [preference];
  }
  if (preference === "pwsh" || preference === "powershell") {
    const candidates: RemoteShell[] = preference === "pwsh"
      ? ["pwsh", "powershell"]
      : ["powershell", "pwsh"];
    // The channel can invoke the requested executable directly. Do not
    // require a working sh just to discover a Windows shell.
    if (executor.transport === "rsh") return candidates;
    const exists = await remoteCommandExists(executor, candidates[0], options.signal);
    if (exists === false) {
      warnings.push(
        `The remote host does not provide ${candidates[0]}; falling back to ${candidates[1]}`,
      );
      return [candidates[1]];
    }
    return candidates;
  }
  return [preference];
}

function shellFailureMessage(failures: unknown[], expected?: RemoteShell): string {
  // Unfamiliar launchers can have their own diagnostics. Keep a shared
  // reason once, without printing individual probes or their command text.
  const first = failures[0];
  if (failures.length > 1 && first instanceof RemoteCommandError && failures.every(
    (error) => error instanceof RemoteCommandError && error.message === first.message,
  )) {
    const { detail, exitCode } = rawProbeFailure(first);
    const reason = channelReason(detail);
    if (reason && exitCode !== 127 && !/PI_SSH_|-EncodedCommand|command -v/i.test(reason)) {
      return reason;
    }
  }
  return expected
    ? `The saved remote shell (${expected}) is unavailable.`
    : "No usable remote shell found. Check the target or set --ssh-shell.";
}

export async function selectRemoteAdapter(
  executor: SshExecutor,
  options: SelectRemoteAdapterOptions = {},
): Promise<SelectedRemote> {
  const channel = executor.transport === "rsh";
  const failures: unknown[] = [];
  const warnings: string[] = [];
  for (const shell of await shellCandidates(executor, options, warnings)) {
    const adapter = createAdapter(
      executor,
      shell,
      options.localPlatform ?? process.platform,
    );
    if (options.expectedPlatform && adapter.platform !== options.expectedPlatform) {
      failures.push(new Error(`Expected ${options.expectedPlatform}, got ${adapter.platform}`));
      continue;
    }
    let workspace: RemoteWorkspace;
    try {
      workspace = await adapter.inspectWorkspace();
    } catch (error) {
      // Connection, authentication, and cancellation errors affect every
      // candidate. Stop immediately instead of reporting one copy per shell.
      throwIfFatalProbeFailure(error, { channel });
      failures.push(error);
      continue;
    }
    // The environment frame already established a working shell. A bad
    // directory or a broken launcher cannot be fixed by changing shells.
    if (options.requestedCwd) {
      try {
        workspace = await adapter.resolveDirectory(workspace, options.requestedCwd);
      } catch (error) {
        throwIfFatalProbeFailure(error, { channel });
        const { detail, exitCode } = rawProbeFailure(error);
        if (exitCode === undefined) throw error;
        const message = /^Remote directory does not exist:/i.test(detail)
          ? detail
          : `Cannot open remote directory: ${options.requestedCwd}`;
        throw new Error(message, { cause: error });
      }
    }
    if (channel) {
      try {
        await checkRemoteShellChannel(executor, shell, options.signal);
      } catch (error) {
        throw channelProbeFailure(error) ?? error;
      }
      if (failures.length && (options.preference === "pwsh" || options.preference === "powershell")) {
        warnings.push(`Could not use ${options.preference}; falling back to ${shell}`);
      }
    }
    return { adapter, workspace, warnings };
  }

  throw new AggregateError(failures, shellFailureMessage(failures, options.expectedShell));
}

export { UnixBashAdapter } from "./unix.ts";
export { WindowsPowerShellAdapter } from "./windows.ts";
export type {
  RemoteAdapter,
  RemoteDirectoryEntry,
  RemoteFindEntry,
  RemoteGrepMatch,
  RemoteGrepOptions,
  RemotePlatform,
  RemoteShell,
  RemoteWorkspace,
  SelectRemoteAdapterOptions,
  SshShellPreference,
} from "./types.ts";
