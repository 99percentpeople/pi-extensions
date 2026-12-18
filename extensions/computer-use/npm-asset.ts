import { createHash } from "node:crypto";
import { gunzipSync } from "node:zlib";

export const targets = ["linux-x64", "linux-arm64", "win32-x64", "win32-arm64", "darwin-x64", "darwin-arm64"] as const;
export type NativeTarget = typeof targets[number];
export interface Digest { sha256: string; size: number; integrity: string; packedSize: number }
export interface Manifest { version: string; targets: Partial<Record<NativeTarget, Digest>> }
export const maxAssetBytes = 16 * 1024 * 1024;
export const executable = (target: NativeTarget) => target.startsWith("win32-") ? "pi-computer.exe" : "pi-computer";
export const nativePackage = "@99percentpeople/pi-computer-use-native";
// npm cannot store multiple tarballs at one name@version. Pin a platform
// prerelease, not a mutable dist-tag or a range resolved for the Pi host.
export const nativeVersion = (version: string, target: NativeTarget) => `${version}-${target}`;
export const digest = (data: Buffer) => createHash("sha256").update(data).digest("hex");
export const integrity = (tgz: Buffer) => "sha512-" + createHash("sha512").update(tgz).digest("base64");
export function tarballUrl(target: NativeTarget, version: string) {
  return new URL(`https://registry.npmjs.org/${nativePackage}/-/${nativePackage.split("/")[1]}-${nativeVersion(version, target)}.tgz`);
}

// Only handle our own pinned npm pack output. No general archive extraction:
// no paths from the archive are opened, and no lifecycle scripts are run.
export function unpack(tgz: Buffer, target: NativeTarget, expected: Digest): Buffer {
  if (tgz.length !== expected.packedSize || integrity(tgz) !== expected.integrity) {
    throw new Error(`npm integrity mismatch for ${nativePackage} (${target})`);
  }
  const tar = gunzipSync(tgz, { maxOutputLength: expected.size + 128 * 1024 });
  const wanted = `package/${executable(target)}`;
  let bytes: Buffer | undefined;
  for (let offset = 0; offset + 512 <= tar.length && tar[offset];) {
    const header = tar.subarray(offset, offset + 512);
    const name = header.toString("utf8", 0, 100).split("\0", 1)[0];
    const size = header.toString("ascii", 124, 136).replace(/[\0 ]+$/, "").trim();
    if (!/^[0-7]+$/.test(size) || (header[156] !== 48 && header[156] !== 0) || header[345] ||
        ![wanted, "package/package.json", "package/LICENSE", "package/README.md"].includes(name)) {
      throw new Error("Unexpected native npm archive entry");
    }
    const length = parseInt(size, 8);
    offset += 512;
    if (offset + length > tar.length) throw new Error("Truncated native npm archive");
    if (name === wanted) {
      if (bytes) throw new Error("Duplicate native npm executable");
      bytes = tar.subarray(offset, offset + length);
    }
    offset += Math.ceil(length / 512) * 512;
  }
  if (!bytes || bytes.length !== expected.size || digest(bytes) !== expected.sha256) {
    throw new Error(`Rust desktop helper checksum mismatch for ${target}`);
  }
  return bytes;
}
