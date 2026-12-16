import { homedir } from "node:os";
import {
  isAbsolute,
  relative,
  resolve,
  sep,
} from "node:path";
import { posix, win32 } from "node:path";

export interface ParsedSshTarget {
  channel?: string;
  target: string;
  port?: number;
  requestedCwd?: string;
}

export function isChannelName(value: unknown): value is string {
  return typeof value === "string" && /^[a-zA-Z0-9][a-zA-Z0-9_.-]*$/.test(value);
}

/** A channel receives the device name as a single argv entry, including internal spaces. */
export function targetValidationError(target: string, mode: "ssh" | "rsh"): string | undefined {
  if (!target) return "SSH target cannot be empty";
  if (target.includes("/")) return "Invalid remote shell channel or target";
  if (target.startsWith("-")) return "Remote target cannot start with '-'";
  if (/\p{Cc}|[^\S ]/u.test(target)) return "Remote target cannot contain control characters or non-space whitespace";
  if (mode === "ssh" && target.includes(" ")) return "SSH target cannot contain whitespace or control characters";
  if (target.trim() !== target) return "Remote target cannot start or end with a space";
}

function splitTarget(input: string): { target: string; suffix?: string } {
  const bracketed = /^(?:([^@\s]+)@)?\[([^\]\s]+)\](?::(.*))?$/.exec(input);
  if (bracketed) {
    const user = bracketed[1] ? `${bracketed[1]}@` : "";
    return { target: user + bracketed[2], suffix: bracketed[3] };
  }

  const separator = input.indexOf(":");
  const target = separator === -1 ? input : input.slice(0, separator);
  if (target.includes("[") || target.includes("]")) {
    throw new Error(`Malformed bracketed SSH target: ${target}`);
  }
  return { target, suffix: separator === -1 ? undefined : input.slice(separator + 1) };
}

/**
 * Parse the part after the host (for example `2201`, `2201:/srv`, or
 * `/srv`). A pure number is an SSH port; a number followed by `:path` is a
 * port plus remote cwd. Every other value keeps the legacy rsync-style cwd
 * meaning. Numeric directories must be written with an explicit `./` prefix.
 */
function parseSuffix(
  suffix: string | undefined,
  input: string,
): { port?: number; requestedCwd?: string } {
  const value = suffix?.trim() || "";
  if (!value) return { requestedCwd: undefined };

  const portAndCwd = /^(\d+)(?::(.*))?$/.exec(value);
  if (!portAndCwd) return { requestedCwd: value };

  const port = Number(portAndCwd[1]);
  if (!Number.isInteger(port) || port < 1 || port > 65_535) {
    const target = input.slice(0, input.indexOf(value));
    throw new Error(
      `Invalid SSH port in ${JSON.stringify(input)}; use ${JSON.stringify(`${target}./${value}`)} for a numeric remote directory`,
    );
  }
  return {
    port,
    requestedCwd: portAndCwd[2]?.trim() || undefined,
  };
}

/**
 * Parse [channel/]host:2201:/srv/project targets. A slash after the first
 * colon belongs to the path. IPv6 literals must use brackets, for
 * example user@[2001:db8::1]:2201:/srv/project.
 */
export function parseSshTarget(value: string, mode: "ssh" | "rsh" = "ssh"): ParsedSshTarget {
  let input = value.trim();
  if (!input) {
    throw new Error(
      "--ssh requires a host, host:path, host:port, or host:port:path value",
    );
  }
  if (/[\0\r\n]/.test(input)) {
    throw new Error("SSH location cannot contain control characters");
  }

  const prefix = /^([^:/]*)\//.exec(input);
  if (prefix) {
    if (!isChannelName(prefix[1])) throw new Error("Invalid remote shell channel name");
    input = input.slice(prefix[0].length);
  }
  const channel = prefix ? { channel: prefix[1] } : {};
  const { target, suffix } = splitTarget(input);
  const error = targetValidationError(target, prefix ? "rsh" : mode);
  if (error) throw new Error(error);
  return { ...channel, target, ...parseSuffix(suffix, input) };
}

export function shellQuote(value: string): string {
  if (value.includes("\0")) throw new Error("Shell values cannot contain NUL bytes");
  return `'${value.replace(/'/g, `'\\''`)}'`;
}

export function expandLocalPath(value: string, cwd: string): string {
  if (value === "~") return homedir();
  if (value.startsWith("~/") || value.startsWith("~\\")) {
    return resolve(homedir(), value.slice(2));
  }
  return resolve(cwd, value);
}

export function normalizeRemoteHomePath(value: string, remoteHome: string): string {
  if (value === "~") return remoteHome;
  if (value.startsWith("~/")) return posix.resolve(remoteHome, value.slice(2));
  if (value.startsWith("~")) {
    throw new Error(`Remote ~user paths are not supported: ${value}`);
  }
  return value;
}

/** Normalize Pi's optional @ path prefix and expand ~ against the remote home. */
export function normalizeRemoteToolPath(value: string, remoteHome: string): string {
  const stripped = value.startsWith("@") ? value.slice(1) : value;
  return normalizeRemoteHomePath(stripped, remoteHome);
}

interface LocalPathApi {
  isAbsolute(value: string): boolean;
  relative(from: string, to: string): string;
  resolve(...paths: string[]): string;
  readonly sep: string;
}

const nativeLocalPathApi: LocalPathApi = { isAbsolute, relative, resolve, sep };

function localPathApi(cwd: string): LocalPathApi {
  return /^[A-Za-z]:[\\/]/.test(cwd) || /^\\\\[^\\]/.test(cwd)
    ? win32
    : nativeLocalPathApi;
}

function isInsideLocalRoot(
  api: LocalPathApi,
  root: string,
  value: string,
): boolean {
  const fromRoot = api.relative(root, value);
  return fromRoot === "" || (
    !fromRoot.startsWith(`..${api.sep}`)
    && fromRoot !== ".."
    && !api.isAbsolute(fromRoot)
  );
}

function toPosix(value: string, separator: string): string {
  return value.split(separator).join(posix.sep);
}

/**
 * Map a cwd accepted by a local Pi tool into the active remote workspace.
 * Relative paths and local paths under localCwd retain their relative position;
 * unrelated absolute paths are interpreted as remote absolute paths.
 */
export function mapCwdToRemote(
  value: string,
  localCwd: string,
  remoteCwd: string,
): string {
  const api = localPathApi(localCwd);
  if (!api.isAbsolute(value)) {
    return posix.resolve(remoteCwd, toPosix(value, api.sep));
  }

  const localRoot = api.resolve(localCwd);
  const absolute = api.resolve(value);
  if (isInsideLocalRoot(api, localRoot, absolute)) {
    const fromRoot = api.relative(localRoot, absolute);
    return fromRoot
      ? posix.resolve(remoteCwd, toPosix(fromRoot, api.sep))
      : posix.normalize(remoteCwd);
  }

  if (
    api === win32
    && (/^[A-Za-z]:[\\/]/.test(value) || /^\\\\[^\\]/.test(value))
  ) {
    throw new Error(
      `Cannot map local absolute cwd to the remote Unix workspace: ${value}`,
    );
  }
  return posix.normalize(toPosix(value, api.sep));
}
