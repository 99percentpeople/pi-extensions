// PE imports contain NUL-terminated ASCII DLL names. Reject known compiler
// runtimes even when staging a prebuilt EXE on a host without LLVM installed.
// Windows provides the UCRT (api-ms-win-crt-*), not the MinGW or VC runtimes.
export function checkWindowsRuntime(bytes: Buffer, target: string) {
  const runtime = /(?:libunwind|libwinpthread-1|libgcc_s_seh-1|libstdc\+\+-6|libc\+\+|vcruntime140(?:_1)?|msvcp140)\.dll(?=\0)/i;
  const dll = runtime.exec(bytes.toString("latin1"))?.[0];
  if (dll) throw new Error(`${target} references ${dll}. Rebuild with build:native; only the EXE is deployed.`);
}
