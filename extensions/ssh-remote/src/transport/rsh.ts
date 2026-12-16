import { createHash } from "node:crypto";
import { targetValidationError } from "../workspace/target.ts";
import {
  boundedErrorText,
  RemoteProcessRunner,
  validateRunOptions,
  type RemoteProcessLaunch,
  type SpawnFunction,
  type SshClientOptions,
  type SshRemoteClient,
  type SshRunOptions,
  type SshRunResult,
} from "./client.ts";

export interface ChannelConfig {
  command: string;
  pty?: string;
}

export interface RemoteShellChannel {
  readonly command: readonly string[];
  readonly pty?: readonly string[];
  readonly id: string;
  readonly label: string;
}

// Only group words. Never expand variables, redirects or shell expressions.
// Preserve backslashes in Windows paths including UNC paths.
export function readWord(input: string): [string, string] {
  let word = "";
  let quote = "";
  let i = 0;
  for (; i < input.length; i++) {
    const char = input[i];
    if (!quote && /\s/.test(char)) break;
    if (char === quote) {
      quote = "";
    } else if (!quote && (char === "'" || char === '"')) {
      quote = char;
    } else if (
      char === "\\" && quote !== "'"
      && (input[i + 1] === '"' || (!quote && /['\s]/.test(input[i + 1] ?? "")))
    ) {
      word += input[++i];
    } else {
      word += char;
    }
  }
  if (quote) throw new Error("Unclosed quote in remote shell command");
  return [word, input.slice(i).trimStart()];
}

function parseCommand(input: string): string[] {
  if (/[\0\r\n]/.test(input)) throw new Error("Invalid remote shell command");
  const argv: string[] = [];
  let rest = input.trim();
  while (rest) {
    const [word, remaining] = readWord(rest);
    argv.push(word);
    rest = remaining;
  }
  if (!argv[0] || /^\{(target|port|command)\}$/.test(argv[0])) {
    throw new Error("A remote shell channel requires a local executable");
  }
  if (argv.includes("{command}") && argv.indexOf("{command}") !== argv.length - 1) {
    throw new Error("{command} must be the last remote shell argument");
  }
  return argv;
}

export function createRemoteShellChannel(config: ChannelConfig): RemoteShellChannel {
  const command = parseCommand(config.command);
  const pty = config.pty === undefined ? undefined : parseCommand(config.pty);
  // Never serialize a local program (or its arguments) into a session.
  const id = createHash("sha256").update(JSON.stringify([command, pty])).digest("hex");
  return { command, pty, id, label: command[0].split(/[\\/]/).at(-1)! };
}

interface ChannelSelection {
  command?: string;
  pty?: string;
  channel?: string;
}

function remoteArgv(command: string): string[] {
  // The Windows adapter emits an executable, fixed switches and one base64
  // payload. POSIX commands, including ones containing quotes, are one script.
  if (/^(?:pwsh|powershell)\.exe -NoLogo -NoProfile(?: -NonInteractive)? -EncodedCommand [A-Za-z0-9+/=]+$/.test(command)) {
    return command.split(" ");
  }
  return ["sh", "-c", command];
}

function launcherTemplate(options: SshClientOptions, interactive: boolean): readonly string[] {
  const { target, port, rsh } = options;
  if (!rsh) throw new Error("Missing remote shell channel");
  const error = targetValidationError(target, "rsh");
  if (error) throw new Error(error);
  if (options.configFile) throw new Error("--ssh-config cannot be combined with a remote shell channel");
  const template = interactive ? rsh.pty : rsh.command;
  if (!template) {
    throw new Error("This channel requires --rsh-pty for PTY jobs. Use pipe mode or configure a PTY command.");
  }
  if (template.includes("{port}") !== (port !== undefined)) {
    throw new Error("A remote shell port requires both an explicit target port and a {port} argument");
  }
  return template;
}

export function buildRshLaunch(
  options: SshClientOptions,
  command: string,
  interactive: boolean,
  env: NodeJS.ProcessEnv,
): RemoteProcessLaunch {
  const { target, port } = options;
  const [file, ...prefix] = launcherTemplate(options, interactive);
  const asString = prefix.at(-1) === "{command}";
  if (asString) prefix.pop();
  if (!prefix.includes("{target}")) prefix.push("{target}");
  const args = prefix.map((arg) => arg === "{target}" ? target : arg === "{port}" ? String(port) : arg);
  args.push(...(asString ? [command] : remoteArgv(command)));
  return { file, args, env, cwd: options.localCwd };
}

/** The exit status belongs to a user-selected program, outside SSH auth. */
export class RemoteCommandError extends Error {}

export class RshClient implements SshRemoteClient {
  readonly transport = "rsh";
  readonly reusesConnection = false;
  private readonly runner: RemoteProcessRunner;
  private disposed = false;

  constructor(readonly options: Readonly<SshClientOptions>, spawnFn?: SpawnFunction) {
    // Reject configuration errors once, before trying different remote shells.
    launcherTemplate(options, false);
    this.runner = new RemoteProcessRunner(spawnFn);
  }

  async run(command: string, options: SshRunOptions = {}): Promise<SshRunResult> {
    if (this.disposed) throw new Error("Remote shell client is closed");
    validateRunOptions(options);
    const launch = buildRshLaunch(this.options, command, false, process.env);
    return this.runner.run(launch, options);
  }

  async runChecked(command: string, options?: SshRunOptions): Promise<SshRunResult> {
    const result = await this.run(command, options);
    if (result.exitCode === 0) return result;
    const detail = boundedErrorText(result.stderr);
    throw new RemoteCommandError(`Remote command failed (${result.exitCode ?? "signal"})${detail ? `: ${detail}` : ""}`);
  }

  dispose(): void {
    this.disposed = true;
    this.runner.dispose();
  }
}

/** Resolve session identifiers exclusively against trusted local definitions. */
export class RemoteShellChannels {
  private readonly known = new Map<string, RemoteShellChannel>();

  constructor(private readonly profiles: Record<string, ChannelConfig> = {}) {}

  select({ command, pty, channel }: ChannelSelection): string | undefined {
    let config: ChannelConfig;
    if (channel !== undefined) {
      if (command !== undefined || pty !== undefined) {
        throw new Error("Choose a named channel or supply a remote shell command");
      }
      if (!Object.hasOwn(this.profiles, channel)) {
        throw new Error(`Unknown remote shell channel: ${channel}`);
      }
      config = this.profiles[channel];
    } else {
      if (command === undefined) {
        if (pty !== undefined) throw new Error("--rsh-pty requires --rsh");
        return undefined;
      }
      config = { command, pty };
    }
    const selected = createRemoteShellChannel(config);
    this.known.set(selected.id, selected);
    return selected.id;
  }

  resolve(id: string | undefined): RemoteShellChannel | undefined {
    if (id === undefined) return undefined;
    const known = this.known.get(id);
    if (known) return known;
    for (const profile of Object.values(this.profiles)) {
      try {
        const channel = createRemoteShellChannel(profile);
        if (channel.id === id) return channel;
      } catch {
        // One invalid local profile must not block unrelated channels.
      }
    }
    throw new Error("The saved remote shell channel is unavailable. Supply the original --rsh and PTY options or restore its local channel definition.");
  }
}
