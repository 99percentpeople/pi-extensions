import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmod, mkdir, readFile, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";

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
const env = darwin ? { ...process.env, MACOSX_DEPLOYMENT_TARGET: "14.0" } : process.env;
execFileSync("cargo", ["build", "--locked", "--release", "--target", target, "--target-dir", "target"], { cwd, env, stdio: "inherit" });
const binary = join(cwd, "target", target, "release", name);
if (darwin) {
  // Sign the final Mach-O before computing its digest (required on Apple Silicon).
  execFileSync("codesign", ["--force", "--sign", "-", "--timestamp=none", binary]);
  execFileSync("codesign", ["--verify", "--strict", binary]);
}
const bytes = await readFile(binary);
const dir = join(cwd, "bin", (windows ? "win32-" : darwin ? "darwin-" : "linux-") + arch);
await mkdir(dir, { recursive: true });
const output = join(dir, name);
await writeFile(output, bytes);
await chmod(output, 0o755);
await writeFile(output + ".sha256", createHash("sha256").update(bytes).digest("hex") + "\n");
console.log(`Built ${output} (${bytes.length} bytes)`);
