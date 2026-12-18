import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmod, mkdir, readFile, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { checkWindowsRuntime } from "./check-computer-windows.ts";

const root = resolve(import.meta.dir, "../extensions/computer-use");
const cwd = join(root, "native");
const target = process.argv[2] ?? execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (\S+)$/m)?.[1];
if (!target || !/^(x86_64|aarch64)-(unknown-linux-(gnu|musl)|pc-windows-(msvc|gnu|gnullvm)|apple-darwin)$/.test(target)) {
  throw new Error("Expected an x86_64 or aarch64 Linux, Windows or macOS Rust target");
}
const windows = target.includes("-windows-");
const darwin = target.endsWith("-apple-darwin");
const name = windows ? "pi-computer.exe" : "pi-computer";
const arch = target.startsWith("x86_64") ? "x64" : "arm64";
const env = { ...process.env };
if (darwin) env.MACOSX_DEPLOYMENT_TARGET = "14.0";
if (windows) {
  // We ship one EXE. Rust must select the static unwinder itself: passing
  // -static to LLVM-MinGW alone still leaves -lunwind in the dynamic group.
  const encoded = env.CARGO_ENCODED_RUSTFLAGS !== undefined;
  const key = encoded ? "CARGO_ENCODED_RUSTFLAGS" : "RUSTFLAGS";
  // MinGW otherwise embeds the link time in the PE header, changing the
  // binary and npm integrity on every retry of the same release tag.
  const timestamp = target.endsWith("-msvc") ? "-Clink-arg=/Brepro" : "-Clink-arg=-Wl,--no-insert-timestamp";
  env[key] = [env[key], "-Ctarget-feature=+crt-static", timestamp].filter(Boolean).join(encoded ? "\x1f" : " ");
}
execFileSync("cargo", ["build", "--locked", "--release", "--target", target, "--target-dir", "target"], { cwd, env, stdio: "inherit" });
const binary = join(cwd, "target", target, "release", name);
if (darwin) {
  // Sign the final Mach-O before computing its digest (required on Apple Silicon).
  execFileSync("codesign", ["--force", "--sign", "-", "--timestamp=none", binary]);
  execFileSync("codesign", ["--verify", "--strict", binary]);
}
const bytes = await readFile(binary);
if (windows) {
  checkWindowsRuntime(bytes, target);
  if (!target.endsWith("-msvc") && bytes.readUInt32LE(bytes.readUInt32LE(0x3c) + 8) !== 0) {
    throw new Error(`Unexpected PE timestamp in ${target}; refusing a non-repeatable release build`);
  }
}
const dir = join(cwd, "bin", (windows ? "win32-" : darwin ? "darwin-" : "linux-") + arch);
await mkdir(dir, { recursive: true });
const output = join(dir, name);
await writeFile(output, bytes);
await chmod(output, 0o755);
await writeFile(output + ".sha256", createHash("sha256").update(bytes).digest("hex") + "\n");
console.log(`Built ${output} (${bytes.length} bytes)`);
