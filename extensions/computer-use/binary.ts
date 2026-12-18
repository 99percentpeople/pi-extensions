import { ColdNativeCache, nativeArtifacts, type ResolveArtifact } from "./artifacts.ts";
import type { NativeTarget } from "./npm-asset.ts";
import { windowsArchitecture, windowsCache, type WindowsShell } from "./windows-cache.ts";

type NativeMode = "serve" | "once" | "overlay";

export interface NativeLaunch {
  local: (signal: AbortSignal) => Promise<string>;
  command: (mode: NativeMode) => string;
}

type Execute = (command: string, input?: Buffer) => Promise<Buffer>;

export interface TargetOptions { passive?: boolean; artifacts?: ResolveArtifact }

type UnixPlatform = "linux" | "darwin";
function targetName(machine: string, platform: UnixPlatform | "win32"): NativeTarget {
  const label = { linux: "Linux", win32: "Windows", darwin: "macOS" }[platform];
  switch (machine.toLowerCase()) {
    case "amd64": case "x64": case "x86_64": return `${platform}-x64`;
    case "arm64": case "aarch64": return `${platform}-arm64`;
    default: throw new Error(`Unsupported ${label} architecture for the Rust desktop helper`);
  }
}

// Commands contain only fixed shell source and a locally verified digest.
// In particular, do not splice the remote HOME, uname output or model data
// into the command. Hash the file, never the protocol pipe. macOS ships BSD
// stat/mv and shasum, not GNU coreutils. Neither backend needs a login shell.
export function unixCache(platform: UnixPlatform, hash: string, action: "probe" | "install" | NativeMode) {
  if (!/^[0-9a-f]{64}$/.test(hash)) throw new Error("Invalid native desktop digest");
  const mac = platform === "darwin";
  const prepare = action === "install";
  const stat = (format: string) => mac ? `stat -f ${format.replace("%a", "%Lp")}` : `stat -c ${format} --`;
  const script = `set -eu
umask 077
PATH=/usr/bin:/bin
export PATH
case "$HOME" in /*) ;; *) exit 1;; esac
uid=$(id -u)
cache="$HOME/.cache"
base="$cache/pi-computer"
dir="$base/${hash}"
bin="$dir/pi-computer"
missing() { ${action === "probe" ? 'printf miss; exit 0' : 'echo "Missing native desktop cache" >&2; exit 1'}; }
unsafe() { echo "Unsafe native desktop cache permissions" >&2; exit 1; }
for d in "$cache" "$base" "$dir"; do
  [ ! -L "$d" ] || unsafe
  if [ ! -d "$d" ]; then ${prepare ? 'mkdir -p -- "$d"' : 'missing'}; fi
  [ "$(${stat("%u")} "$d")" = "$uid" ] || unsafe
  mode=$(${stat("%a")} "$d")
  [ $((0$mode & 022)) -eq 0 ] || unsafe
done
valid() {
  [ ! -L "$1" ] && [ -f "$1" ] && [ "$(${stat("%u:%a")} "$1")" = "$uid:700" ] &&
    sum=$(${mac ? "shasum -a 256" : "sha256sum"} < "$1") && [ "\${sum%% *}" = "${hash}" ]
}
` + (prepare ? `tmp=$(mktemp "$dir/.upload.XXXXXXXX")
trap 'rm -f -- "$tmp"' EXIT
cat > "$tmp"
chmod 700 "$tmp"
valid "$tmp" || { echo "Rust desktop helper checksum mismatch" >&2; exit 1; }
[ ! -d "$bin" ] && [ ! -L "$bin" ] || unsafe
${mac ? "mv -f" : "mv -fT --"} "$tmp" "$bin"` : action === "probe" ? `valid "$bin" || missing
printf hit` : `valid "$bin" || { echo "Rust desktop helper changed. Reopen the session." >&2; exit 1; }
exec "$bin" ${action}`);
  return "exec /bin/sh -c '" + script.replaceAll("'", "'\\''") + "'";
}

export async function prepareNative(remote: Execute | undefined, options: TargetOptions, platform: UnixPlatform | WindowsShell, signal: AbortSignal): Promise<NativeLaunch> {
  const unix = platform === "linux" || platform === "darwin";
  const machine = remote ? (await remote(unix ? "uname -m" : windowsArchitecture(platform))).toString().trim() : process.arch;
  const target = targetName(machine, unix ? platform : "win32");
  signal.throwIfAborted();
  const asset = await (options.artifacts ?? nativeArtifacts)(target, !!options.passive);
  const hash = asset.sha256;
  signal.throwIfAborted();
  const command = (action: NativeMode | "probe" | "install") => unix ? unixCache(platform, hash, action) : windowsCache(platform, hash, action);
  if (remote) {
    const result = (await remote(command("probe"))).toString();
    if (result === "miss") {
      if (options.passive) throw new ColdNativeCache("Rust desktop helper not yet cached");
      // A warm remote needs neither a download nor even a local cache entry.
      const { bytes } = await asset.load(signal);
      signal.throwIfAborted();
      await remote(command("install"), bytes);
    } else if (result !== "hit") throw new Error("Invalid remote desktop cache response");
  }
  return { local: async signal => (await asset.load(signal)).file, command };
}
