const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const os = require("node:os");
const path = require("node:path");
const { DatabaseSync } = require("node:sqlite");
const { createAutoRecovery } = require("../src/auto-recovery");
const { readLocalThreadMetadata, readLocalThreadAnchor } = require("../src/codex-desktop-bridge");

(async () => {
  const home = await fs.mkdtemp(path.join(os.tmpdir(), "scan-test-"));
  try {
    const db = new DatabaseSync(path.join(home, "state_1.sqlite"));
    try {
      db.exec("CREATE TABLE threads(id TEXT, updated_at INTEGER, archived INTEGER);" +
        "INSERT INTO threads VALUES ('old',1,0),('goal',2,0),('new',3,0),('archived',4,1)");
    } finally { db.close(); }
    assert.equal(await readLocalThreadAnchor(home), "new");
    assert.equal((await readLocalThreadMetadata(home)).length, 3);
    assert.deepEqual((await readLocalThreadMetadata(home, { cutoff: 3000, recentGoals: ["goal"] })).map(t => t.id), ["new", "goal"]);
  } finally { await fs.rm(home, { recursive: true, force: true }); }

  let now = 1800000000000, reads = 0;
  const threads = Array.from({ length: 201 }, (_, id) => ({
    id: String(id), kind: "codex", hostId: "local", status: "idle", updatedAt: now / 1000,
  }));
  const rec = createAutoRecovery({ now: () => now, loadJournal: async () => null,
    getAccounts: async () => ({ accounts: [], activeAccountId: "active" }), getAnchor: async () => "0",
    bridge: { listThreads: async () => ({ threads }), readThread: async id => {
      reads++;
      return { thread: threads[Number(id)], turns: [] };
    } },
  });
  rec.configure(true, now - 10000);
  for (const expected of [64, 128, 192, 201, 201]) {
    await rec.tick();
    assert.equal(reads, expected);
    now += 3000;
  }
  threads[50].updatedAt++;
  await rec.tick();
  assert.equal(reads, 202);
  console.log("Bounded recovery scan, cache reuse and SQLite filters passed.");
})().catch(error => { console.error(error); process.exitCode = 1; });
