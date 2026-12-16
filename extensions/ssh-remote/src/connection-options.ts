import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import type { SshShellPreference } from "./adapters/index.ts";
import type { SshTransportPreference } from "./transport/client.ts";
import { readWord, type RemoteShellChannels } from "./transport/rsh.ts";
import { expandLocalPath, parseSshTarget } from "./workspace/target.ts";

// Pi owns the CLI argv. Both the CLI and the editor feed these same fields
// to resolveConnectionOptions, with the editor taking the target positionally.
const flags = [
  ["ssh", "target", "Remote workspace: [channel/][user@]host[:port][:path]"],
  ["ssh-config", "configFile", "Alternate local OpenSSH config file used with --ssh"],
  ["ssh-shell", "shell", "Remote shell: auto, bash, zsh, pwsh, or powershell"],
  ["ssh-transport", "transport", "SSH transport: auto, openssh, or ssh2"],
  ["rsh", "command", "Remote shell launcher, e.g. 'paxri exec --pipe'"],
  ["rsh-pty", "pty", "Interactive launcher for background PTYs with --rsh"],
  ["rsh-channel", "channel", "Named remote shell channel from ssh-remote.channels in 99extensions.json"],
] as const;

type Field = typeof flags[number][1];
type ConnectionArgs = Partial<Record<Field, string>>;

export function registerConnectionFlags(pi: ExtensionAPI): () => ConnectionArgs {
  for (const [name, , description] of flags) {
    pi.registerFlag(name, { type: "string", description });
  }
  return () => {
    const args: ConnectionArgs = {};
    for (const [name, key] of flags) {
      const value = pi.getFlag(name);
      if (value === undefined) continue;
      if (typeof value !== "string" || !value.trim()) throw new Error(`--${name} requires a value`);
      args[key] = value;
    }
    return args;
  };
}

// Pi reserves -e for loading extensions at startup.
const slashOptions = new Map<string, Field>([["-e", "command"]]);
for (const [name, key] of flags) {
  if (key !== "target") slashOptions.set(`--${name}`, key);
}

/** Keep old unquoted paths with spaces, backslashes or apostrophes intact. */
function readTarget(input: string): [string, string] {
  if (/^(?:[^\s'"]+:|[^/:\s'"]+\/)?['"]/.test(input)) return readWord(input);
  const end = input.search(/\s+(?=--|-e(?:\s|=|$))/);
  return end < 0 ? [input, ""] : [input.slice(0, end), input.slice(end).trimStart()];
}

/** Parse only user-entered slash command options. Tool arguments are always targets. */
export function parseConnectArgs(input: string): ConnectionArgs & { target: string } {
  let rest = input.trim();
  const args: ConnectionArgs = {};
  let target: string | undefined;
  while (rest) {
    if (!rest.startsWith("-")) {
      if (target !== undefined) throw new Error("Expected a single SSH target");
      [target, rest] = readTarget(rest);
      continue;
    }
    const option = rest.match(/^[^=\s]+/)![0];
    const key = slashOptions.get(option);
    if (!key) throw new Error(`Unknown SSH option: ${option}`);
    if (args[key] !== undefined) throw new Error(`Duplicate option ${option}`);
    rest = rest.slice(option.length);
    if (rest.startsWith("=")) {
      rest = rest.slice(1);
    } else {
      rest = rest.trimStart();
      if (rest.startsWith("-")) throw new Error(`${option} requires a value`);
    }
    const [value, remaining] = readWord(rest);
    if (!value.trim()) throw new Error(`${option} requires a value`);
    args[key] = value;
    rest = remaining;
  }
  if (!target) throw new Error("Expected [channel/][user@]host[:port][:path]");
  return { target, ...args };
}

function parseTransportPreference(value?: string): SshTransportPreference | undefined {
  if (value === undefined || value === "auto" || value === "openssh" || value === "ssh2") return value;
  throw new Error("--ssh-transport must be one of: auto, openssh, ssh2");
}

function parseShellPreference(value?: string): SshShellPreference {
  if (value === undefined) return "auto";
  if (
    value === "auto"
    || value === "bash"
    || value === "zsh"
    || value === "pwsh"
    || value === "powershell"
  ) {
    return value;
  }
  throw new Error("--ssh-shell must be one of: auto, bash, zsh, pwsh, powershell");
}

export function resolveConnectionOptions(
  args: ConnectionArgs,
  cwd: string,
  channels: RemoteShellChannels,
  resumingChannel = false,
) {
  const viaChannel = resumingChannel || args.channel !== undefined || args.command !== undefined;
  const location = args.target === undefined ? undefined : parseSshTarget(args.target, viaChannel ? "rsh" : "ssh");
  if (location?.channel && args.channel !== undefined) {
    throw new Error("Choose either a channel/target prefix or --rsh-channel");
  }
  const channel = location?.channel ?? args.channel;
  const rshId = channels.select({ channel, command: args.command, pty: args.pty });
  const configFile = args.configFile ? expandLocalPath(args.configFile, cwd) : undefined;
  const shellPreference = parseShellPreference(args.shell);
  const transportPreference = parseTransportPreference(args.transport);
  return { location, channel, rshId, configFile, shellPreference, transportPreference };
}
