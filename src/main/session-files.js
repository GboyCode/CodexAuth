const fs = require("node:fs/promises");
const { watch } = require("node:fs");
const path = require("node:path");
const locations = require("./paths");
const platform = require("./config");

const rollout = /^rollout-.*\.jsonl(?:\.gz|\.zst)?$/;
const indexes = new Map();
let previousListing;
const rescanMs = platform.isMac ? 300000 : 15000;

async function listRollouts(dir, paths) {
  const entries = await fs.readdir(dir, { withFileTypes: true }).catch(() => []);
  for (const entry of entries) {
    const file = path.join(dir, entry.name);
    if (entry.isDirectory()) await listRollouts(file, paths);
    else if (entry.isFile() && rollout.test(entry.name)) paths.push(file);
  }
}

// A resumed thread can be in any date folder. Use mtimes from the whole tree
// on first read, after structural changes and periodically in case events drop.
function directoryIndex(dir) {
  if (indexes.has(dir)) return indexes.get(dir);
  let watcher, onChange, expires = 0;
  let files = new Map(), listing = [];
  const dirty = new Set();
  let queue = Promise.resolve();

  function close() {
    watcher?.close();
    watcher = null;
    expires = 0;
  }

  function listen(callback = onChange) {
    onChange = callback;
    if (watcher) return;
    try {
      watcher = watch(dir, { recursive: true, persistent: false }, (event, name) => {
        const file = name && path.join(dir, String(name));
        if (event === "change" && file && files.has(file)) dirty.add(file);
        else if (event === "change" && file && !rollout.test(path.basename(file))) return;
        else expires = 0;
        onChange?.();
      });
      watcher.on("error", close);
    } catch {
      // Missing or unsupported directories are retried on the next read.
      close();
    }
  }

  async function refresh() {
    if (!indexes.has(dir)) return [];
    listen();
    const full = !watcher || Date.now() >= expires;
    if (!full && !dirty.size) return listing;
    const paths = full ? [] : [...dirty];
    dirty.clear();
    if (full) {
      expires = Date.now() + rescanMs;
      await listRollouts(dir, paths);
    }
    const next = full ? new Map() : files;
    for (let i = 0; i < paths.length; i += 16) {
      const batch = paths.slice(i, i + 16);
      const stats = await Promise.all(batch.map(file => fs.lstat(file).catch(() => null)));
      stats.forEach((stat, j) => {
        const file = batch[j];
        if (stat?.isFile()) next.set(file, { path: file, mtimeMs: stat.mtimeMs, size: stat.size });
        else next.delete(file);
      });
    }
    files = next;
    listing = [...files.values()];
    return listing;
  }

  const index = {
    listen, close,
    invalidate() { expires = 0; },
    read() {
      queue = queue.then(refresh, refresh);
      return queue;
    },
  };
  indexes.set(dir, index);
  return index;
}

async function walkSessionFiles(dir) {
  const roots = [dir];
  if (path.resolve(dir) === path.resolve(locations.sessionsDir())) roots.push(path.join(locations.codexDir(), "archived_sessions"));
  const lists = await Promise.all(roots.map(root => directoryIndex(root).read()));
  if (previousListing?.lists.length === lists.length && lists.every((list, i) => list === previousListing.lists[i])) {
    return previousListing.files;
  }
  const files = lists.flat().sort((a, b) => b.mtimeMs - a.mtimeMs);
  previousListing = { lists, files };
  return files;
}

function invalidate() {
  for (const index of indexes.values()) index.invalidate();
}

function dispose() {
  for (const index of indexes.values()) index.close();
  indexes.clear();
  previousListing = null;
}

module.exports = { directoryIndex, walkSessionFiles, invalidate, dispose };
