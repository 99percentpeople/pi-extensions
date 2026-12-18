// By default only validate the local stage; publication is restricted to
// the corresponding tag job. Retrying a partial release must not change pins.
import { execFileSync } from "node:child_process";
import { readFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { integrity, nativePackage, nativeVersion, tarballUrl, targets, unpack, type Manifest } from "../extensions/computer-use/npm-asset.ts";

const dist = resolve(import.meta.dirname, "../dist");
const main = join(dist, "computer-use");
const { version, name } = JSON.parse(await readFile(join(main, "package.json"), "utf8"));
const manifest: Manifest = JSON.parse(await readFile(join(main, "native-manifest.json"), "utf8"));
const publish = process.argv.includes("--publish");
if (name !== "@99percentpeople/pi-computer-use" || version !== manifest.version ||
    (publish && (process.env.GITHUB_ACTIONS !== "true" || process.env.GITHUB_REF !== `refs/tags/computer-use-v${version}`))) {
  throw new Error("Invalid Computer Use release or tag");
}
const tarballs = targets.map(target => ({ target, file: join(dist, "computer-native", `${target}.tgz`) }));
for (const { target, file } of tarballs) {
  const entry = manifest.targets[target];
  if (!entry) throw new Error(`Missing release helper: ${target}`);
  unpack(await readFile(file), target, entry);
}
const pending = [];
for (const { target, file } of tarballs) {
  const id = `${nativePackage}@${nativeVersion(version, target)}`;
  if (!publish) { console.log(`Verified ${id}`); continue; }
  const available = async () => {
    const response = await fetch(tarballUrl(target, version), { redirect: "error", signal: AbortSignal.timeout(30_000) });
    if (response.status === 404) { await response.body?.cancel(); return false; }
    if (response.status !== 200) throw new Error(`npm HTTP ${response.status} checking ${id}`);
    if (integrity(Buffer.from(await response.arrayBuffer())) !== manifest.targets[target]!.integrity) {
      throw new Error(`Published ${id} differs from this build. Refusing to publish the extension.`);
    }
    return true;
  };
  if (await available()) continue;
  pending.push({ target, file, id, available });
}
// Verify every existing pin before publishing anything new. Submit missing
// platforms once, then let npm process them concurrently. Never retry a PUT.
for (const { target, file } of pending) {
  execFileSync("npm", ["publish", "--ignore-scripts", "--access", "public", "--tag", target, file], { stdio: "inherit" });
}
// npm can acknowledge publication several minutes before the tarball is
// readable. Only a 404 is pending; any mismatch still blocks the main package.
const deadline = Date.now() + 20 * 60_000;
while (pending.length) {
  await delay(15_000);
  for (const item of [...pending]) {
    if (!await item.available()) continue;
    console.log(`Verified ${item.id} on npm`);
    pending.splice(pending.indexOf(item), 1);
  }
  if (pending.length && Date.now() >= deadline) {
    throw new Error(`Not yet available on npm: ${pending.map(item => item.id).join(", ")}`);
  }
}
