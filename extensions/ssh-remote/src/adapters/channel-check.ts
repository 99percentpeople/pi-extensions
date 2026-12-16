import { randomBytes } from "node:crypto";
import type { SshExecutor } from "../transport/client.ts";
import type { RemoteShell } from "./types.ts";
import { buildPowerShellInvocation } from "./windows.ts";

// A working shell probe is insufficient. A launcher can join argv, drop
// stdin or mask exit codes and still return a plausible HOME and cwd.
export async function checkRemoteShellChannel(
  executor: SshExecutor,
  shell: RemoteShell,
  signal?: AbortSignal,
): Promise<void> {
  const input = Buffer.concat([Buffer.from([0, 13, 10, 26, 128, 255]), randomBytes(16)]);
  const prefix = "PI channel check\n";
  const stderr = "PI_CHANNEL_STDERR";
  const exitCode = 37;
  const windows = shell === "pwsh" || shell === "powershell";
  const command = windows
    ? buildPowerShellInvocation(shell, `
$ErrorActionPreference = 'Stop'
$stdinStream = [Console]::OpenStandardInput()
$stdoutStream = [Console]::OpenStandardOutput()
$header = [Convert]::FromBase64String('${Buffer.from(prefix).toString("base64")}')
$stdoutStream.Write($header, 0, $header.Length)
$bytes = New-Object byte[] ${input.length}
$offset = 0
while ($offset -lt $bytes.Length) {
  $n = $stdinStream.Read($bytes, $offset, $bytes.Length - $offset)
  if ($n -le 0) { break }
  $offset += $n
}
$stdoutStream.Write($bytes, 0, $offset)
$stdoutStream.Flush()
[Console]::Error.Write('${stderr}')
exit ${exitCode}
`)
    : `printf '%s\\n' 'PI channel check' && cat && printf '%s' '${stderr}' >&2 && exit ${exitCode}`;

  const result = await executor.run(command, { input, timeoutSeconds: 10, signal });
  if (!result.stdout.subarray(0, prefix.length).equals(Buffer.from(prefix))) {
    throw new Error(
      "Remote shell channel check failed: command arguments or stdout changed. "
        + "For launchers that accept one command string, end the template with {target} {command}.",
    );
  }
  if (!result.stdout.subarray(prefix.length).equals(input)) {
    throw new Error(
      "Remote shell channel check failed: binary stdin/stdout did not round-trip. "
        + "Forward stdin (for example, docker exec -i) and disable PTY allocation for pipe commands.",
    );
  }
  if (!result.stderr.includes(stderr)) {
    throw new Error("Remote shell channel check failed: the launcher must forward stderr separately.");
  }
  if (result.exitCode !== exitCode) {
    throw new Error(
      `Remote shell channel check failed: expected exit code ${exitCode}, got ${result.exitCode ?? "a signal"}. `
        + "The launcher must forward the remote exit code.",
    );
  }
}
