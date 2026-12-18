// Pack exactly the bytes we intend to publish. npm publish receives these
// tarballs, not the directories: re-packing could invalidate the SRI pins.
import { execFileSync } from "node:child_process";
import { chmod, copyFile, mkdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { checkWindowsRuntime } from "./check-computer-windows.ts";
import { digest, executable, integrity, maxAssetBytes, nativePackage, nativeVersion, targets, unpack, type Manifest } from "../extensions/computer-use/npm-asset.ts";

const source = resolve(import.meta.dirname, "../extensions/computer-use");
const out = resolve(source, "../../dist/computer-native");
const { version, license, repository, author, publishConfig } = JSON.parse(await readFile(join(source, "package.json"), "utf8"));
const manifest: Manifest = { version, targets: {} };
await rm(out, { force: true, recursive: true });
await mkdir(out, { recursive: true });
for (const target of targets) {
  const name = nativePackage;
  const file = executable(target);
  const input = join(source, "native/bin", target, file);
  const bytes = await readFile(input).catch(error => {
    if (error.code === "ENOENT" && process.env.PI_TEST_COMPUTER_RELEASE !== "1") return undefined;
    throw error;
  });
  if (!bytes) continue; // Ordinary JS checks don't require a cross compiler.
  const sha256 = digest(bytes);
  if (!bytes.length || bytes.length > maxAssetBytes || sha256 !== (await readFile(input + ".sha256", "utf8")).trim()) {
    throw new Error(`Invalid native build for ${target}`);
  }
  const [os, cpu] = target.split("-");
  if (os === "win32") checkWindowsRuntime(bytes, target);
  const cwd = join(out, target);
  await mkdir(cwd);
  const pkg = {
    name, version: nativeVersion(version, target), description: `Native Computer Use worker for ${target}. Installed on demand by @99percentpeople/pi-computer-use.`,
    license, repository, author, publishConfig: { ...publishConfig, tag: target }, os: [os], cpu: [cpu], files: [file],
  };
  await writeFile(join(cwd, "package.json"), JSON.stringify(pkg, null, 2) + "\n");
  await copyFile(join(source, "LICENSE"), join(cwd, "LICENSE"));
  await writeFile(join(cwd, file), bytes);
  await chmod(join(cwd, file), 0o755);
  const output = execFileSync("npm", ["pack", "--json", "--offline", "--ignore-scripts", "--workspaces=false"], { cwd, encoding: "utf8" });
  const result = JSON.parse(output);
  const pack = Array.isArray(result) ? result[0] : result[name]; // npm 12 keys results by package name.
  const tgz = await readFile(join(cwd, pack.filename));
  const entry = { sha256, size: bytes.length, integrity: integrity(tgz), packedSize: tgz.length };
  if (pack.name !== name || pack.version !== pkg.version || pack.integrity !== entry.integrity || tgz.length > maxAssetBytes) {
    throw new Error(`Invalid npm pack result for ${name}`);
  }
  unpack(tgz, target, entry);
  manifest.targets[target] = entry;
  await rename(join(cwd, pack.filename), join(out, `${target}.tgz`));
  console.log(`${name}@${pkg.version}: ${tgz.length} bytes`);
}
await writeFile(join(source, "native-manifest.json"), JSON.stringify(manifest, null, 2) + "\n");
if (Object.keys(manifest.targets).length !== targets.length) console.warn("Partial Computer Use build for local checks only; not publishable.");
