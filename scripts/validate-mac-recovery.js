// Synthetic SQLite databases and process snapshots. All commands (including
// queue, open and shutdown) are simulated and never reach a real application.
const assert = require("node:assert/strict");
const { mkdtempSync, rmSync, writeFileSync } = require("node:fs");
const { tmpdir } = require("node:os");
const path = require("node:path");
const { DatabaseSync } = require("node:sqlite");
const { createMacRecovery, desktopPid } = require("../src/mac-recovery");
const { createAutoRecovery, CONTINUE_PROMPT } = require("../src/auto-recovery");

const id = "12345678-1234-4321-abcd-123456789abc";
const bundle = "/Applications/ChatGPT.app";
const executable = bundle + "/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex";
const processes = "100 1 " + bundle + "/Contents/MacOS/ChatGPT\n101 100 " + executable;
const now = 1800000000000;
const goals = { readGoal: async () => null, listGoals: async () => [] };

async function scenario(mode) {
  const home = mkdtempSync(path.join(tmpdir(), "mac-recovery-"));
  const db = new DatabaseSync(path.join(home, "state_5.sqlite"));
  try {
    db.prepare("ATTACH DATABASE ? AS h").run(path.join(home, "thread_history_1.sqlite"));
    db.prepare("ATTACH DATABASE ? AS q").run(path.join(home, "queue_1.sqlite"));
    db.exec(`CREATE TABLE threads(id,updated_at,history_mode,source,originator,archived,rollout_path);
      CREATE TABLE h.thread_turns(thread_id,turn_id,rollout_ordinal,status,started_at,completed_at,error_json,first_user_item_id);
      CREATE TABLE h.thread_items(thread_id,turn_id,item_id,item_type,item_json);
      CREATE TABLE h.thread_history_projection_state(thread_id,next_rollout_byte_offset);
      CREATE TABLE q.queued_items(thread_id)`);
    let targetId = id;
    let projectionId = id;
    if (mode === "paired-recovery") {
      const logical = "67498087-1b34-4f48-b53e-90fd81d0357c";
      const physical = "d3142b1b-8394-4e45-933d-e750cc485c85";
      targetId = logical;
      projectionId = physical;
      const file = path.join(home, `rollout-2026-11-30T16-15-12-${logical}_${physical}.jsonl`);
      const content = JSON.stringify({ type: "event_msg", payload: { type: "task_complete", turn_id: "failed-phys" } }) + "\n";
      const size = Buffer.byteLength(content);
      writeFileSync(file, content);
      db.prepare("INSERT INTO threads VALUES(?,?,'paginated','vscode','Codex Desktop',0,?)").run(logical, now / 1000, file);
      db.prepare("INSERT INTO h.thread_history_projection_state VALUES(?,?)").run(logical, size + 1000);
      db.prepare("INSERT INTO h.thread_history_projection_state VALUES(?,?)").run(physical, size);
      db.prepare("INSERT INTO h.thread_turns VALUES(?,'older-log',1,'interrupted',0,0,NULL,NULL)").run(logical);
      db.prepare("INSERT INTO h.thread_turns VALUES(?,'failed-phys',2,'failed',?,?,?,NULL)").run(
        physical, now / 1000 - 1, now / 1000, JSON.stringify({ codexErrorInfo: "usageLimitExceeded" })
      );
    } else {
      const rollout = path.join(home, "rollout");
      writeFileSync(rollout, "x");
      db.prepare("INSERT INTO threads VALUES(?,?,'paginated','vscode','Codex Desktop',0,?)").run(id, now / 1000, rollout);
      db.prepare("INSERT INTO h.thread_history_projection_state VALUES(?,1)").run(id);
      db.prepare("INSERT INTO h.thread_turns VALUES(?,'failed1',1,'failed',?,?,?,NULL)").run(id, now/1000-1, now/1000, JSON.stringify({ codexErrorInfo: "usageLimitExceeded" }));
      if (mode.startsWith("paired-")) {
        const logical = "67498087-1b34-4f48-b53e-90fd81d0357c";
        const physical = "d3142b1b-8394-4e45-933d-e750cc485c85";
        const file = path.join(home, `rollout-2026-11-13T00-07-09-${logical}_${physical}.jsonl`);
        const record = (type, turnId) => JSON.stringify({ type: "event_msg", payload: { type, turn_id: turnId } }) + "\n";
        const content = record("task_complete", mode === "paired-wrong-turn" ? "different" : "finished") + record("thread_settings_applied");
        const size = Buffer.byteLength(content);
        writeFileSync(file, mode === "paired-lag" ? content + record("task_started", "new") : content);
        db.prepare("INSERT INTO threads VALUES(?,?,'paginated','vscode','Codex Desktop',0,?)").run(logical, now/1000-10000, file);
        const addOffset = db.prepare("INSERT INTO h.thread_history_projection_state VALUES(?,?)");
        addOffset.run(logical, size+1000);
        addOffset.run(physical, size);
        const addTurn = db.prepare("INSERT INTO h.thread_turns VALUES(?,?,1,?,0,0,NULL,NULL)");
        addTurn.run(logical, "older", "interrupted");
        addTurn.run(physical, "finished", mode === "paired-busy" ? "inProgress" : "completed");
      }
      db.exec("ALTER TABLE h.thread_turns ADD COLUMN rollout_byte_offset; ALTER TABLE h.thread_turns ADD COLUMN rollout_end_byte_offset");
      if (mode.startsWith("finished")) {
        const event = payload => JSON.stringify({ type: "event_msg", payload }) + "\n";
        const quota = { limit_id: "codex", primary: { used_percent: mode === "finished-near" ? 99 : 100 } };
        const content = event({ type: "token_count", rate_limits: quota })
          + event({ type: "task_complete", turn_id: mode === "finished-wrong-turn" ? "other" : "failed1" });
        writeFileSync(rollout, content);
        db.prepare("UPDATE h.thread_turns SET status='completed',error_json=NULL,rollout_byte_offset=0,rollout_end_byte_offset=?").run(Buffer.byteLength(content));
        db.prepare("UPDATE h.thread_history_projection_state SET next_rollout_byte_offset=?").run(Buffer.byteLength(content));
      }
    }
    if (mode === "paired-recovery") {
      db.exec("ALTER TABLE h.thread_turns ADD COLUMN rollout_byte_offset; ALTER TABLE h.thread_turns ADD COLUMN rollout_end_byte_offset");
    }
    const actions = [], accounts = ["a","b"].map(id => ({ id, identity: { userId: id, planType: "plus" } }));
    const bridge = createMacRecovery({ home, goals, resolveExecutable: async () => executable, run: async (bin, args, options) => {
      if (bin === "/bin/ps") return { stdout: processes };
      if (args[1] === "--help") return { stdout: "--thread --message" };
      if (bin === executable) {
        assert.deepEqual(args, ["queue","--thread",targetId,"--message",CONTINUE_PROMPT]);
        assert.equal(options.env.CODEX_HOME, home);
        actions.push("enqueue");
        if (mode === "uncertain") throw new Error("lost response");
        return {};
      }
      assert.equal(bin, "/usr/bin/open");
      assert.equal(args[1], bundle);
      assert.equal(args[2], "-u");
      if (args[3] === "codex://threads/wake/" + targetId) {
        actions.push("wake");
        db.prepare("INSERT INTO h.thread_turns VALUES(?,'resumed',3,'inProgress',?,NULL,NULL,'message',NULL,NULL)").run(projectionId,now/1000);
        db.prepare("INSERT INTO h.thread_items VALUES(?,'resumed','message','userMessage',?)").run(projectionId, JSON.stringify({ content: [{ text: mode === "manual" ? "Manual input" : CONTINUE_PROMPT }] }));
      } else { assert.equal(args[3], "codex://threads/" + targetId + "?hostId=local"); actions.push("open"); }
      return {};
    }});
    let active = "a", journal, clock = now;
    if (mode === "unknown") db.exec("UPDATE threads SET history_mode='legacy'");
    if (mode === "other") db.exec("INSERT INTO h.thread_turns VALUES('archived-other','work',1,'inProgress',0,NULL,NULL,NULL,NULL,NULL)");
    if (mode === "queued") db.exec("INSERT INTO q.queued_items VALUES('other')");
    const engine = createAutoRecovery({ bridge: { ...bridge, readUsage: async () => ({ accountId: active,
      exhausted: active === "a" && mode !== "finished-live-near", ordinaryUsageAllowed: active === "b" || mode === "replenished" }) }, requireSourceLimit: true,
      now: () => clock, getAnchor: async () => targetId, loadJournal: async () => journal,
      saveJournal: async state => { journal = structuredClone(state); },
      getAccounts: async () => ({ activeAccountId: active, accounts }), runAccountOperation: fn => fn(),
      checkCandidate: async () => ({ available: true }),
      beforeSwitch: async details => { assert.equal(details.taskCount, mode.startsWith("finished") ? 0 : 1); actions.push("countdown"); return mode === "cancel" ? "cancelled" : "elapsed"; },
      switchAccount: async (to, from, allowed, checkJobs, landingThread) => {
        assert.equal(landingThread, targetId);
        if (mode === "race") db.exec("INSERT INTO q.queued_items VALUES('new-task')");
        if (mode === "lag") writeFileSync(path.join(home, "rollout"), "new unprojected events");
        assert.equal(allowed(), true);
        const target = await bridge.beforeQuit(checkJobs);
        assert.deepEqual(target, { pid: 100, bundle }); assert.equal(from, "a");
        actions.push("switch"); active = to;
      },
    });
    engine.configure(true, now - 2000);
    for (let i = 0; i < 5; i++) { await engine.tick(); clock += 3000; }
    if (mode === "finished") {
      assert.deepEqual(actions, ["countdown", "switch", "open"]);
      assert.equal(journal.pending, null);
    } else if (["normal", "paired-idle", "paired-recovery", "uncertain", "manual"].includes(mode)) {
      const expected = ["countdown", "switch", "enqueue"];
      if (mode !== "uncertain") expected.push("wake");
      if (mode !== "uncertain") expected.push("open");
      assert.deepEqual(actions, expected);
      assert.equal(engine.getStatus().state, ["normal", "paired-idle", "paired-recovery"].includes(mode) ? "resumed" : "attention");
    } else {
      assert.equal(active, "a");
      assert.ok(!actions.includes("enqueue"));
      if (["finished-near", "finished-wrong-turn", "finished-live-near", "unknown", "other", "queued", "replenished", "paired-busy", "paired-wrong-turn", "paired-lag"].includes(mode)) assert.deepEqual(actions, []);
      else assert.ok(actions.includes("countdown"));
      if (mode === "paired-lag" || mode === "paired-wrong-turn") {
        assert.deepEqual(journal.events.map(e => e.reason), ["history-not-synced"]);
        assert.deepEqual(journal.handled, []);
      }
    }
  } finally { db.close(); rmSync(home, { recursive: true, force: true }); }
}

(async () => {
  assert.throws(() => desktopPid(processes + "\n202 1 /usr/local/bin/codex", bundle));
  assert.throws(() => desktopPid(processes + "\n203 1 /Applications/Codex.app/Contents/MacOS/Codex", bundle));
  for (const mode of ["finished","finished-near","finished-wrong-turn","finished-live-near","paired-idle","paired-recovery","paired-busy","paired-lag","paired-wrong-turn","normal","cancel","unknown","other","queued","replenished","race","lag","uncertain","manual"]) await scenario(mode);
  console.log("Mac recovery passed: countdown, account/turn identity, desktop queue and wake, cancellation, busy work, stale projection, final preflight and duplicate prevention.");
})().catch(error => { console.error(error); process.exitCode = 1; });
