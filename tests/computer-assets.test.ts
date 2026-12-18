import assert from "node:assert/strict";
import { chmod, lstat, mkdir, mkdtemp, readFile, readdir, rm, symlink, writeFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test, type TestContext } from "node:test";
import { pathToFileURL } from "node:url";
import { gzipSync } from "node:zlib";
import { artifactStore, ColdNativeCache } from "../extensions/computer-use/artifacts.ts";
import { digest, executable, integrity, maxAssetBytes, targets, unpack, type Manifest, type NativeTarget } from "../extensions/computer-use/npm-asset.ts";
import { prepareNative, unixCache } from "../extensions/computer-use/binary.ts";
import { createTarget } from "../extensions/computer-use/transport.ts";
import { windowsArchitecture, windowsCache } from "../extensions/computer-use/windows-cache.ts";
import { checkWindowsRuntime } from "../scripts/check-computer-windows.ts";

test("standalone Windows helpers reject external compiler runtimes before deployment or packaging", () => {
  const system = "KERNEL32.dll\0api-ms-win-crt-runtime-l1-1-0.dll\0";
  checkWindowsRuntime(Buffer.from(system), "win32-arm64");
  for (const dll of ["libunwind.dll", "LIBUNWIND.DLL", "libwinpthread-1.dll", "VCRUNTIME140_1.dll"]) {
    assert.throws(() => checkWindowsRuntime(Buffer.from(`${system}${dll}\0user32.dll\0`), "win32-x64"),
      (error: Error) => error.message.includes(`win32-x64 references ${dll}`));
  }
});

// These bytes are only hashed or uploaded to a fake executor, never executed.
const bytes = (target: NativeTarget) => Buffer.from(`fixture:${target}`);
const version = "9.8.7";
const filename = (target: NativeTarget) => `pi-computer-use-native-${version}-${target}.tgz`;
function pack(target: NativeTarget, path = `package/${executable(target)}`, type = "0", count = 1) {
  const block = Buffer.alloc(1024);
  block.write(path);
  block.write(bytes(target).length.toString(8).padStart(11, "0"), 124);
  block.write(type, 156);
  bytes(target).copy(block, 512);
  return gzipSync(Buffer.concat([...Array(count).fill(block), Buffer.alloc(1024)]));
}
function entry(target: NativeTarget, tgz = pack(target)) {
  return { sha256: digest(bytes(target)), size: bytes(target).length, integrity: integrity(tgz), packedSize: tgz.length };
}
async function fixture(t: TestContext) {
  const root = await mkdtemp(join(tmpdir(), "computer-assets-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const cache = join(root, "cache");
  const manifest: Manifest = { version, targets: {} };
  for (const target of targets) manifest.targets[target] = entry(target);
  await writeFile(join(root, "package.json"), JSON.stringify({ version }));
  const save = () => writeFile(join(root, "native-manifest.json"), JSON.stringify(manifest));
  await save();
  const calls: string[] = [];
  let respond = async (url: string): Promise<Response> => {
    const target = targets.find(target => url.endsWith("/" + filename(target)));
    assert.ok(target);
    return new Response(pack(target));
  };
  const store = () => artifactStore(pathToFileURL(root + "/"), cache, async (input, options) => {
    assert.equal(options?.redirect, "error");
    assert.equal(options?.credentials, "omit");
    calls.push(String(input));
    return respond(String(input));
  });
  return { root, cache, manifest, save, calls, store, reply: (fn: typeof respond) => { respond = fn; } };
}

test("explicit local use downloads one pinned asset, shares a cold start, then verifies it offline on every launch", async t => {
  const f = await fixture(t);
  const artifacts = f.store();
  const prepare = (passive: boolean) => prepareNative(undefined, { artifacts, passive }, "linux", t.signal);
  const probe = await prepare(true);
  await assert.rejects(probe.local(t.signal), ColdNativeCache);
  await assert.rejects(lstat(f.cache), { code: "ENOENT" });
  const launch = await prepare(false);
  assert.deepEqual(f.calls, []);
  const [file, other] = await Promise.all([launch.local(t.signal), launch.local(t.signal)]);
  assert.equal(file, other);
  const target = `linux-${process.arch}` as NativeTarget;
  assert.deepEqual(f.calls, [`https://registry.npmjs.org/@99percentpeople/pi-computer-use-native/-/${filename(target)}`]);
  assert.deepEqual(await readFile(file), bytes(target));
  if (process.platform !== "win32") assert.equal((await lstat(file)).mode & 0o777, 0o700);
  f.reply(async () => assert.fail("unexpected network access"));
  const offline = await f.store()(target, true);
  assert.equal((await offline.load(t.signal)).file, file);
  await writeFile(file, Buffer.alloc(bytes(target).length));
  await assert.rejects(launch.local(t.signal), /checksum mismatch/);
  assert.equal(f.calls.length, 1);
});

test("SSH resolves the target, not Pi's host: warm probes need no download, cold probes never deploy", async t => {
  const f = await fixture(t);
  const artifacts = f.store();
  for (const target of targets) {
    const windows = target.startsWith("win32");
    const platform = windows ? "pwsh" : target.startsWith("darwin") ? "darwin" : "linux";
    const arch = target.endsWith("arm64") ? (platform === "linux" ? "aarch64" : "arm64") : windows ? "AMD64" : "x86_64";
    const hash = digest(bytes(target));
    const expected = (action: Parameters<typeof unixCache>[2]) => platform === "pwsh" ? windowsCache(platform, hash, action) : unixCache(platform, hash, action);
    let warm = true, uploads = 0;
    const count = f.calls.length;
    const remote = async (command: string, input?: Buffer) => {
      if (command === (windows ? windowsArchitecture("pwsh") : "uname -m")) return Buffer.from(arch);
      if (command === expected("probe")) return Buffer.from(warm ? "hit" : "miss");
      assert.equal(command, expected("install"));
      assert.deepEqual(input, bytes(target));
      uploads++;
      warm = true;
      return Buffer.alloc(0);
    };
    const prepare = (passive: boolean) => prepareNative(remote, { passive, artifacts }, platform, t.signal);
    assert.equal((await prepare(true)).command("serve"), expected("serve"));
    assert.equal((await prepare(false)).command("overlay"), expected("overlay"));
    warm = false;
    await assert.rejects(prepare(true), ColdNativeCache);
    assert.equal(uploads, 0);
    assert.equal(f.calls.length, count);
    assert.equal((await prepare(false)).command("once"), expected("once"));
    assert.equal(uploads, 1);
    assert.equal(f.calls.at(-1), `https://registry.npmjs.org/@99percentpeople/pi-computer-use-native/-/${filename(target)}`);
    warm = false;
    await prepare(false);
    assert.equal(uploads, 2);
    assert.equal(f.calls.length, count + 1);
  }
});

test("download rejects invalid manifests, foreign redirects, HTTP errors, truncation, overflow and digest mismatch before installation", async t => {
  const f = await fixture(t);
  const target = "win32-arm64";
  const make = () => f.store()(target, false);
  const valid = f.manifest.targets[target]!;
  for (const bad of [{ ...valid, sha256: "../../escape" }, { ...valid, size: maxAssetBytes + 1 }, { ...valid, size: 0 }]) {
    f.manifest.targets[target] = bad;
    await f.save();
    await assert.rejects(make(), /manifest/);
  }
  f.manifest.targets[target] = valid;
  f.manifest.version = "1.2.3";
  await f.save();
  await assert.rejects(make(), /manifest version/);
  assert.equal(f.calls.length, 0);
  f.manifest.version = version;
  await f.save();
  const asset = await make();
  const dir = join(f.cache, "pi-computer", valid.sha256);
  for (const response of [new Response(null, { status: 404 }), Response.redirect("https://example.invalid/asset"),
    Response.redirect("http://registry.npmjs.org/asset"), new Response("short"), new Response(Buffer.alloc(valid.packedSize + 1)),
    new Response(Buffer.alloc(valid.packedSize)), new Response(pack(target), { headers: { "Content-Length": "999999" } })]) {
    f.reply(async () => response);
    await assert.rejects(asset.load(t.signal), /download|size|integrity/);
    assert.deepEqual(await readdir(dir), []);
  }
  assert.equal(f.calls.length, 7);
  const abort = new AbortController();
  f.reply(async () => { abort.abort(); return new Response(pack(target)); });
  await assert.rejects(asset.load(abort.signal), /abort/i);
  assert.deepEqual(await readdir(dir), []);
  f.reply(async () => new Response(pack(target)));
  assert.equal((await asset.load(t.signal)).file, join(dir, executable(target)));
});

test("even a pinned archive must contain exactly one regular matching binary and no unexpected paths", () => {
  const target = "linux-arm64";
  for (const tgz of [pack(target, "../file"), pack(target, undefined, "2"), pack(target, undefined, "0", 2), pack("win32-x64")]) {
    assert.throws(() => unpack(tgz, target, entry(target, tgz)), /archive entry|Duplicate/);
  }
  assert.throws(() => unpack(pack(target), target, { ...entry(target), sha256: "0".repeat(64) }), /checksum/);
});

test("stopping while the host fetches a cross-platform target prevents SSH installation and dispatch", async t => {
  const f = await fixture(t);
  const stop = new AbortController();
  const target = "darwin-arm64";
  const hash = digest(bytes(target));
  const commands: string[] = [];
  f.reply(async () => { stop.abort(); return new Response(pack(target)); });
  const remote = createTarget({ kind: "remote", target: "devbox", platform: "unix", shell: "sh", duplex: true,
    async run(command, options) {
      commands.push(command);
      const result = command === "uname -s" ? "Darwin" : command === "uname -m" ? "arm64" : "miss";
      options.onStdout!(Buffer.from(result));
      return { exitCode: 0, stdout: Buffer.alloc(0), stderr: Buffer.alloc(0) };
    },
  }, true, { artifacts: f.store() });
  await assert.rejects(remote.invoke({ action: "click" }, stop.signal), /abort/i);
  assert.deepEqual(commands, ["uname -s", "uname -m", unixCache("darwin", hash, "probe")]);
  assert.equal(f.calls.length, 1);
  await remote.close?.();
});

// Run the actual minified npm entry and the staged executable in a child with
// no display or desktop credentials. Nothing is downloaded from the network.
const stage = new URL("../dist/computer-use/", import.meta.url);
const built = new URL(`../dist/computer-native/linux-${process.arch}.tgz`, import.meta.url);
test("staged extension stays cold on import, uses a real npm tarball once and launches offline after restart", {
  skip: process.platform !== "linux" || !existsSync(built) || !existsSync(new URL("index.min.js", stage)),
}, async t => {
  const home = await mkdtemp(join(tmpdir(), "computer-package-"));
  t.after(() => rm(home, { force: true, recursive: true }));
  const run = `
    import assert from 'node:assert/strict';
    import { EventEmitter } from 'node:events';
    import { readFileSync } from 'node:fs';
    let calls = 0;
    const pkg = JSON.parse(readFileSync('package.json'));
    globalThis.fetch = async url => {
      calls++;
      assert.equal(url.href, 'https://registry.npmjs.org/@99percentpeople/pi-computer-use-native/-/pi-computer-use-native-' + pkg.version + '-linux-' + process.arch + '.tgz');
      assert.equal(process.env.OFFLINE, '0');
      return new Response(readFileSync('../computer-native/linux-' + process.arch + '.tgz'));
    };
    const { default: computer } = await import('./index.min.js');
    let tool;
    computer({ events: new EventEmitter(), on() {}, registerCommand() {}, registerTool(t) { tool = t; } });
    assert.equal(calls, 0);
    await assert.rejects(tool.execute('status', {action:'status'}, undefined, undefined, {cwd:process.cwd()}), /No DISPLAY/);
    assert.equal(calls, process.env.OFFLINE === '1' ? 0 : 1);
  `;
  for (const OFFLINE of ["0", "1"]) execFileSync(process.execPath, ["--input-type=module", "-e", run], {
    cwd: stage, timeout: 15_000, env: { HOME: home, PATH: "", OFFLINE },
  });
});

test("private cache rejects symlinks and shared directories before downloading", { skip: process.platform === "win32" }, async t => {
  const f = await fixture(t);
  await mkdir(f.cache, { mode: 0o700 });
  const path = join(f.cache, "pi-computer");
  const asset = await f.store()("darwin-arm64", false);
  await symlink(f.root, path);
  await assert.rejects(asset.load(t.signal), /Unsafe/);
  await rm(path);
  await mkdir(path);
  await chmod(path, 0o777);
  await assert.rejects(asset.load(t.signal), /Unsafe/);
  assert.deepEqual(f.calls, []);
});
