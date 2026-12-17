import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";
import type { RemoteWorkspace } from "../adapters/types.ts";
import type { SshExecutor, SshRunOptions, SshRunResult } from "../transport/client.ts";

// Trusted extensions can request a one-connection executor. No credentials,
// connection options, lifecycle methods or model-facing shell tool are exported.
export const SSH_EXEC_REQUEST = "@99percentpeople/pi-ssh-remote/exec-v1";

export type RemoteExecution =
  | { kind: "unavailable"; reason: string }
  | {
      kind: "remote";
      target: string;
      duplex?: boolean;
      platform: RemoteWorkspace["platform"];
      shell: RemoteWorkspace["shell"];
      run(command: string, options: SshRunOptions): Promise<SshRunResult>;
    };

interface Active {
  kind: "active";
  workspace: RemoteWorkspace;
  client: SshExecutor;
  session: { target: string };
}
type State = Active | { kind: "disabled" | "connecting" } | { kind: "failed"; error: string };

export function registerWorkspaceExec(pi: ExtensionAPI, current: () => State): void {
  pi.events.on(SSH_EXEC_REQUEST, (request: unknown) => {
    const req = request as { version?: number; claim?: (execution: RemoteExecution) => void };
    if (req?.version !== 1 || typeof req.claim !== "function") return;
    const active = current();
    if (active.kind === "disabled") return;
    if (active.kind !== "active") {
      req.claim({ kind: "unavailable", reason: active.kind === "failed"
        ? "SSH remote unavailable: " + active.error : "SSH remote is connecting" });
      return;
    }
    const assertCurrent = () => {
      const state = current();
      if (state.kind !== "active" || state.client !== active.client) throw new Error("SSH connection changed");
    };
    req.claim({
      kind: "remote", target: active.session.target, duplex: !!active.client.transport,
      platform: active.workspace.platform, shell: active.workspace.shell,
      async run(command, options) {
        assertCurrent();
        options.signal?.throwIfAborted();
        const { onStdin } = options;
        const result = await active.client.run(command, onStdin ? {
          ...options,
          onStdin: write => onStdin(data => {
            if (data !== undefined) {
              assertCurrent();
              options.signal?.throwIfAborted();
            }
            write(data);
          }),
        } : options);
        assertCurrent();
        return result;
      },
    });
  });
}
