const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const os = require("node:os");
const path = require("node:path");
const { createSwitchTransaction } = require("../src/accounts/transaction");
const { diagnosticReport } = require("../src/diagnostics");

(async () => {
  const home = await fs.mkdtemp(path.join(os.tmpdir(), "switch-journal-"));
  try {
    const file = path.join(home, "auth.json");
    const journal = path.join(home, "switch.pending");
    let commit = null;
    const transaction = () => createSwitchTransaction({
      home, journal, stopped: async () => {}, readCommit: async () => commit,
      encrypt: text => Buffer.from(text).toString("base64"),
      decrypt: text => Buffer.from(text, "base64").toString(), write: fs.writeFile,
    });
    const index = {};
    const apply = () => transaction().apply(index, [
      { name: "auth.json", before: "", after: "replacement" },
      { name: "installation_id", before: null, after: "new" },
    ], () => {});
    await fs.writeFile(file, "");
    await apply();
    await transaction().recover();
    assert.equal(await fs.readFile(file, "utf8"), "");
    await assert.rejects(fs.stat(path.join(home, "installation_id")), { code: "ENOENT" });
    await apply();
    await fs.writeFile(file, "external");
    await assert.rejects(transaction().recover(), { code: "SWITCH_RECOVERY" });
    assert.equal(await fs.readFile(file, "utf8"), "external");
    await fs.stat(journal);
    await fs.writeFile(file, "replacement");
    await transaction().recover();
    await apply();
    commit = index.switchCommit;
    await transaction().recover();
    assert.equal(await fs.readFile(file, "utf8"), "replacement");
    await assert.rejects(fs.stat(journal), { code: "ENOENT" });
    await fs.writeFile(file, "");
    await fs.rm(path.join(home, "installation_id"));
    await apply();
    await fs.writeFile(file, "new login");
    await transaction().recover({ acceptExternal: async names => {
      assert.deepEqual(names, ["auth.json"]);
      return true;
    } });
    assert.ok((await fs.readdir(home)).some(name => name.startsWith("switch-conflict-")));
    assert.equal(await fs.readFile(file, "utf8"), "new login");
    const report = diagnosticReport({ settings: {}, accounts: [{ identity: "PRIVATE", id: "PRIVATE",
      onlineQuotaStatus: { error: "PRIVATE" } }], recovery: { message: "PRIVATE" } });
    assert.equal(report.failedChecks, 1);
    assert.ok(!JSON.stringify(report).includes("PRIVATE"));
    console.log("Switch journal, external changes and diagnostic redaction passed.");
  } finally { await fs.rm(home, { recursive: true, force: true }); }
})().catch(error => { console.error(error); process.exitCode = 1; });
