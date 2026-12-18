// The published npm package pins the size and digest of each release asset.
// Only Pi's host fetches binaries. Nothing here runs at extension load time.
import { randomUUID } from "node:crypto";
import { chmod, link, lstat, mkdir, readFile, unlink, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { isAbsolute, join } from "node:path";
import { fileURLToPath } from "node:url";

import { digest, executable, maxAssetBytes, tarballUrl, targets, unpack, type Digest, type Manifest, type NativeTarget } from "./npm-asset.ts";

export type ResolveArtifact = (target: NativeTarget, passive: boolean) => Promise<{
  sha256: string;
  load(signal: AbortSignal): Promise<{ file: string; bytes: Buffer }>;
}>;
export class ColdNativeCache extends Error {}

function hostCache() {
  const appData = process.env.LOCALAPPDATA;
  if (process.platform === "win32" && appData && isAbsolute(appData)) return appData;
  return join(homedir(), ".cache");
}

const missing = (error: unknown) => (error as NodeJS.ErrnoException)?.code === "ENOENT";
async function checkPath(path: string, directory: boolean, privateMode: boolean) {
  const info = await lstat(path);
  const unix = process.platform !== "win32";
  if ((directory ? !info.isDirectory() : !info.isFile()) || info.isSymbolicLink() ||
      (unix && (info.uid !== process.getuid!() || (info.mode & (privateMode ? 0o077 : 0o022)) !== 0))) {
    throw new Error("Unsafe native desktop cache permissions or link");
  }
  return info;
}

async function cached(file: string, expected: Digest, signal: AbortSignal) {
  const info = await checkPath(file, false, true);
  if (info.size !== expected.size || (process.platform !== "win32" && (info.mode & 0o7777) !== 0o700)) {
    throw new Error("Invalid native desktop cache size or permissions");
  }
  const bytes = await readFile(file, { signal });
  if (bytes.length !== expected.size || digest(bytes) !== expected.sha256) throw new Error("Rust desktop helper checksum mismatch");
  return { file, bytes };
}

async function download(target: NativeTarget, version: string, expected: Digest, signal: AbortSignal, request: typeof fetch) {
  const timeout = AbortSignal.any([signal, AbortSignal.timeout(60_000)]);
  timeout.throwIfAborted();
  const response = await request(tarballUrl(target, version), { redirect: "error", credentials: "omit", signal: timeout });
  if (response.status !== 200 || !response.body) {
    await response.body?.cancel();
    throw new Error(`Desktop helper download failed for ${target}@${version} (npm HTTP ${response.status})`);
  }
  const reader = response.body.getReader();
  const tgz = Buffer.alloc(expected.packedSize);
  let offset = 0;
  try {
    const length = response.headers.get("content-length");
    if (length !== null && Number(length) !== tgz.length) throw new Error("Unexpected npm download size");
    for (;;) {
      timeout.throwIfAborted();
      const { done, value } = await reader.read();
      if (done) break;
      if (offset + value.byteLength > tgz.length) throw new Error("Oversized npm download");
      tgz.set(value, offset);
      offset += value.byteLength;
    }
  } finally { await reader.cancel().catch(() => {}); }
  timeout.throwIfAborted();
  return unpack(tgz.subarray(0, offset), target, expected);
}

async function install(file: string, bytes: Buffer, signal: AbortSignal) {
  // Publish a complete file without replacing another process's copy. The
  // caller always verifies the winning file before execution or SSH upload.
  const tmp = `${file}.${randomUUID()}.tmp`;
  try {
    await writeFile(tmp, bytes, { mode: 0o600, flag: "wx", signal });
    await chmod(tmp, 0o700);
    signal.throwIfAborted();
    await link(tmp, file).catch(error => { if (error.code !== "EEXIST") throw error; });
  } finally { await unlink(tmp).catch(error => { if (!missing(error)) throw error; }); }
}

export function artifactStore(root: URL, cache = hostCache(), request: typeof fetch = globalThis.fetch): ResolveArtifact {
  const pending = new Map<string, Promise<void>>();
  return async (target, passive) => {
    if (!targets.includes(target)) throw new Error("Unsupported desktop target");
    const pkg = JSON.parse(await readFile(new URL("package.json", root), "utf8"));
    const name = executable(target);
    const unavailable = (): never => {
      if (passive) throw new ColdNativeCache("Rust desktop helper not yet cached");
      throw new Error(`No native build for ${target}. Run build:native for this target or install a released Computer Use package.`);
    };
    // A checkout uses local native builds. Published packages only trust
    // their bundled manifest, never a digest found next to a cached file.
    if (pkg.private === true) {
      const file = fileURLToPath(new URL(`native/bin/${target}/${name}`, root));
      const hash = await readFile(file + ".sha256", "utf8").catch(error => { if (missing(error)) unavailable(); throw error; });
      const sha256 = hash.trim();
      if (!/^[a-f0-9]{64}$/.test(sha256)) throw new Error("Invalid local desktop digest");
      return { sha256, async load(signal) {
        const bytes = await readFile(file, { signal });
        if (!bytes.length || digest(bytes) !== sha256) throw new Error(`Rust desktop helper checksum mismatch for ${target}`);
        return { file, bytes };
      } };
    }
    const manifest: Manifest = JSON.parse(await readFile(new URL("native-manifest.json", root), "utf8"));
    if (manifest.version !== pkg.version || !/^\d+\.\d+\.\d+(?:-[\w.-]+)?$/.test(manifest.version)) {
      throw new Error("Invalid native desktop manifest version");
    }
    const expected = manifest.targets[target] ?? unavailable();
    if (!/^[0-9a-f]{64}$/.test(expected.sha256) || !/^sha512-[a-zA-Z0-9+/]{86}==$/.test(expected.integrity) ||
        ![expected.size, expected.packedSize].every(n => Number.isSafeInteger(n) && n > 0 && n <= maxAssetBytes)) {
      throw new Error(`Invalid native desktop manifest entry for ${target}`);
    }
    const base = join(cache, "pi-computer");
    const dir = join(base, expected.sha256);
    const file = join(dir, name);
    return { sha256: expected.sha256, async load(signal) {
      signal.throwIfAborted();
      for (const path of [cache, base, dir]) {
        if (!passive) await mkdir(path, { mode: 0o700 }).catch(error => { if (error.code !== "EEXIST") throw error; });
        await checkPath(path, true, path !== cache).catch(error => { if (passive && missing(error)) unavailable(); throw error; });
      }
      try { return await cached(file, expected, signal); }
      catch (error) { if (!missing(error)) throw error; }
      if (passive) unavailable();
      // Serialize cold starts for this digest. A cancelled waiter cannot
      // launch anything, and a failed transfer never poisons the next call.
      let work = pending.get(file);
      if (!work) {
        work = download(target, manifest.version, expected, signal, request).then(bytes => install(file, bytes, signal))
          .finally(() => pending.delete(file));
        pending.set(file, work);
      }
      await work;
      signal.throwIfAborted();
      return cached(file, expected, signal);
    } };
  };
}

export const nativeArtifacts = artifactStore(new URL(".", import.meta.url));
