const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const path = require("node:path");
const os = require("node:os");
const vm = require("node:vm");
const { createRequire } = require("node:module");
const { EventEmitter } = require("node:events");
const { loadMain } = require("./main-fixture");

const realRequire = createRequire(path.resolve(__dirname, "../src/main.js"));
function fixture(root, modules = {}) {
  return vm.createContext({
    require: name => modules[name] ?? (name === "electron" ? { app: { getLoginItemSettings: () => ({ openAtLogin: false }) } } : realRequire(name)),
    process: { platform: "darwin", env: { CODEX_HOME: root } }, console, Buffer, setTimeout, clearTimeout,
  });
}

async function checkSnapshots(root) {
  const context = fixture(root);
  const { currentState } = loadMain(context, "main/app-state");
  let reads = 0, authReads = 0, barrier = Promise.resolve();
  context.waitForIndexMutations = () => barrier;
  context.readIndex = async () => { reads++; return { accounts: [] }; };
  context.readCurrentAuth = async () => {
    authReads++;
    return { identity: { email: "fixture@example.com" }, content: "dummy" };
  };
  const first = currentState({ compact: true });
  const shared = context.readViewSource();
  barrier = Promise.resolve();
  const next = context.readViewSource();
  const [snapshot, before, after] = await Promise.all([first, shared, next]);
  assert.notEqual(before, after);
  assert.equal(reads, 2);
  assert.equal(authReads, 2);
  assert.equal(snapshot.current.fingerprint, undefined);
  assert.equal(snapshot.diagnostics, undefined);
  await context.readViewSource();
  assert.equal(reads, 3, "completed reads must not cache auth");

  const { readAccountSnapshot, rememberAccountPatch } = await import("../src/ui/shared/refresh.mjs");
  const load = async () => ({ accounts: [{ id: "A" }, { id: "B" }] });
  const pending = readAccountSnapshot(load);
  rememberAccountPatch({ id: "B", patch: { needsReauth: true } });
  rememberAccountPatch({ id: "B", patch: { subscription: "updated" } });
  assert.deepEqual((await pending).accounts, [{ id: "A" }, { id: "B", needsReauth: true, subscription: "updated" }]);
  assert.deepEqual(await readAccountSnapshot(load), await load());
}

async function checkCommittedPatch(root) {
  const context = fixture(root);
  loadMain(context, "main/quota-refresh");
  const messages = [];
  context.broadcastStateChanged = message => messages.push(message);
  context.mutateIndex = async () => { throw Error("commit failed"); };
  await assert.rejects(context.saveAccountChange(), /commit failed/);
  context.mutateIndex = async () => null;
  await context.saveAccountChange();
  assert.equal(messages.length, 0);
  context.mutateIndex = async () => ({
    id: "standby", identity: { email: "fixture@example.com" },
    quotaSnapshot: { schemaVersion: 2, source: "local", identityKey: "fixture", authFingerprint: "dummy",
      session: { usedPercent: 25, estimatedUsedPercent: 50 } },
  });
  await context.saveAccountChange();
  assert.equal(messages.length, 1);
  const [{ scope, id, patch }] = messages;
  assert.equal(scope, "account-quota");
  assert.equal(id, "standby");
  assert.equal(patch.quotaSnapshot.session.usedPercent, 25);
  assert.doesNotMatch(JSON.stringify(patch), /fixture|identityKey|authFingerprint|estimatedUsedPercent/);
}

async function checkFiles(root) {
  const dir = path.join(root, "sessions");
  const archive = path.join(root, "archived_sessions");
  const old = path.join("2024", "rollout-old.jsonl");
  await fs.mkdir(path.join(dir, "2024"), { recursive: true });
  await fs.mkdir(archive);
  await fs.writeFile(path.join(dir, old), "1");
  await fs.writeFile(path.join(dir, "other.jsonl"), "");
  await fs.writeFile(path.join(archive, "rollout-archive.jsonl.gz"), "2");
  const events = new Map();
  let time = 0, stats = 0, unavailable = false;
  const context = fixture(root, {
    "node:fs/promises": { ...fs, lstat: file => { stats++; return fs.lstat(file); } },
    "node:fs": { watch(folder, options, callback) {
      if (unavailable) throw Error("No watcher");
      const watcher = new EventEmitter();
      watcher.close = () => events.delete(folder);
      events.set(folder, { callback, watcher });
      return watcher;
    } },
  });
  context.Date = { now: () => time };
  const sessions = loadMain(context, "main/session-files");
  const read = () => sessions.walkSessionFiles(dir);
  assert.equal((await read()).length, 2);
  assert.equal(stats, 2);
  await read();
  assert.equal(stats, 2, "unchanged files aren't inspected again");
  await fs.appendFile(path.join(dir, old), "3");
  await fs.utimes(path.join(dir, old), new Date(), new Date(Date.now() + 5000));
  events.get(dir).callback("change", old);
  events.get(dir).callback("change", old);
  const [latest] = await read();
  assert.equal(latest.path, path.join(dir, old));
  assert.equal(latest.size, 2);
  assert.equal(stats, 3, "bursts only restat the changed file once");
  await fs.unlink(path.join(dir, old));
  events.get(dir).callback("rename", old);
  assert.equal((await read()).length, 1);
  await fs.writeFile(path.join(dir, "rollout-new.jsonl.zst"), "4");
  time += 300001;
  assert.equal((await read()).length, 2, "periodic reconciliation handles missed events");
  unavailable = true;
  events.get(dir).watcher.emit("error", Error("watch failed"));
  await read();
  await fs.unlink(path.join(dir, "rollout-new.jsonl.zst"));
  assert.equal((await read()).length, 1, "unwatched roots are always rechecked");
  sessions.dispose();
  assert.equal(events.size, 0);
}

async function run() {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), "codexauth-reads-"));
  try {
    await checkSnapshots(root);
    await checkCommittedPatch(root);
    await checkFiles(root);
    console.log("Shared display reads, concurrent deltas and incremental session files passed.");
  } finally {
    await fs.rm(root, { recursive: true, force: true });
  }
}

run().catch(error => { console.error(error); process.exitCode = 1; });
