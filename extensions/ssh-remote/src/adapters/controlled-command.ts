import {
  validateRunOptions,
  type SshExecutor,
  type SshRunOptions,
  type SshRunResult,
} from "../transport/client.ts";

/**
 * Keep the primary channel alive until the independent, time-bounded control
 * request has finished. Killing a local launcher first can leave the remote
 * command running and remove the only record of its identity.
 */
export async function runControlledCommand(
  executor: SshExecutor,
  command: string,
  options: SshRunOptions,
  stopRemote: () => Promise<void>,
  checked = false,
): Promise<SshRunResult> {
  validateRunOptions(options);
  const { signal, timeoutSeconds, ...runOptions } = options;
  const transport = new AbortController();
  let stopReason: string | undefined;
  let stopping: Promise<void> | undefined;
  let timeout: ReturnType<typeof setTimeout> | undefined;

  const stop = (reason: string): void => {
    if (stopping) return;
    stopReason = reason;
    stopping = stopRemote().catch(() => {
      // Cancellation must still release the local process when the control
      // channel is unavailable. Preserve Pi's abort/timeout error contract.
      options.onStderr?.(Buffer.from("\nRemote process cleanup could not be confirmed.\n"));
    }).finally(() => transport.abort());
  };
  const onAbort = () => stop("aborted");
  signal?.addEventListener("abort", onAbort, { once: true });
  if (timeoutSeconds !== undefined) {
    timeout = setTimeout(() => stop(`timeout:${timeoutSeconds}`), timeoutSeconds * 1000);
    timeout.unref?.();
  }

  let result: SshRunResult;
  try {
    const primary = { ...runOptions, signal: transport.signal };
    result = checked
      ? await executor.runChecked(command, primary)
      : await executor.run(command, primary);
  } catch (error) {
    if (stopReason) throw new Error(stopReason, { cause: error });
    throw error;
  } finally {
    if (timeout) clearTimeout(timeout);
    signal?.removeEventListener("abort", onAbort);
    await stopping;
  }
  if (stopReason) throw new Error(stopReason);
  return result;
}
