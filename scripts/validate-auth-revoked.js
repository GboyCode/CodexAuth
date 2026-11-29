const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { DatabaseSync } = require("node:sqlite");
const { classifyAuthLogRow, latestAuthRevocation, readAuthRevocation, AUTH_REVOKED_REASON } = require("../src/auth-revocation");
const { responseError } = require("../src/quota/online-accounts");
const english = require("../src/ui/locales/en");

const NOW = Date.parse("2026-11-29T08:00:00Z");
const sec = (ms) => Math.floor(ms / 1000);

// Shapes copied from real Codex feedback_tags rows (identifiers removed).
const revoked401 = 'auth_mode="Chatgpt" auth_error="401" auth_error_code="token_revoked"';
const revokedFollowupFailed = `${revoked401} auth_recovery_phase="reload" auth_recovery_followup_success="false" auth_recovery_followup_status="401"`;
const permanentFailure = 'auth_recovery_mode="managed" auth_recovery_phase="refresh_token" auth_recovery_outcome="recovery_failed_permanent"';
const recovered = 'auth_recovery_mode="managed" auth_recovery_phase="reload" auth_recovery_outcome="recovery_succeeded"';
const healthy = 'auth_mode="Chatgpt" auth_error="" auth_error_code="" auth_recovery_outcome=""';

// Row classification.
assert.equal(classifyAuthLogRow(revoked401), null, "a bare 401 is still being recovered by Codex");
assert.equal(classifyAuthLogRow(revokedFollowupFailed).kind, "failure");
assert.equal(classifyAuthLogRow(revokedFollowupFailed).code, "token_revoked");
assert.equal(classifyAuthLogRow(permanentFailure).kind, "failure");
assert.equal(classifyAuthLogRow(recovered).kind, "success");
assert.equal(classifyAuthLogRow(healthy), null);
assert.equal(classifyAuthLogRow('auth_error_code="usage_limit" auth_recovery_followup_success="false"'), null);

const row = (offsetMs, body) => ({ ts: sec(NOW + offsetMs), ts_nanos: 0, feedback_log_body: body });

// 1. Unrecovered failure after the sign-in was written: flagged.
let found = latestAuthRevocation([row(1000, revoked401), row(2000, recovered), row(3000, revokedFollowupFailed), row(3000, permanentFailure)], NOW);
assert.ok(found, "revocation after the live sign-in is detected");
assert.equal(found.at, NOW + 3000, "the streak start is reported");
// 2. Failure before auth.json changed (user signed in again): ignored.
assert.equal(latestAuthRevocation([row(1000, permanentFailure)], NOW + 5000), null);
// 3. Failure followed by a successful recovery: ignored.
assert.equal(latestAuthRevocation([row(1000, permanentFailure), row(2000, recovered)], NOW), null);

// End-to-end against a temporary logs_2.sqlite with the real schema.
const dir = fs.mkdtempSync(path.join(os.tmpdir(), "codexauth-revoked-"));
try {
  const dbPath = path.join(dir, "logs_2.sqlite");
  const db = new DatabaseSync(dbPath);
  db.exec(`CREATE TABLE logs (id INTEGER PRIMARY KEY AUTOINCREMENT, ts INTEGER NOT NULL, ts_nanos INTEGER NOT NULL,
    level TEXT NOT NULL, target TEXT NOT NULL, feedback_log_body TEXT, module_path TEXT, file TEXT, line INTEGER,
    thread_id TEXT, process_uuid TEXT, estimated_bytes INTEGER NOT NULL DEFAULT 0);
    CREATE INDEX idx_logs_ts ON logs(ts DESC, ts_nanos DESC, id DESC);`);
  const insert = db.prepare("insert into logs (ts, ts_nanos, level, target, feedback_log_body) values (?, ?, 'INFO', 'feedback_tags', ?)");
  insert.run(sec(NOW + 1000), 0, healthy);
  insert.run(sec(NOW + 2000), 500000000, revokedFollowupFailed);
  insert.run(sec(NOW + 2000), 600000000, permanentFailure);
  db.close();

  found = readAuthRevocation({ dbPath, sinceMs: NOW, now: NOW + 60000 });
  assert.ok(found, "reads the failure from sqlite");
  assert.equal(found.at, NOW + 2500, "uses ts_nanos for ordering and time");
  assert.equal(readAuthRevocation({ dbPath, sinceMs: NOW + 10000, now: NOW + 60000 }), null, "newer sign-in wins");
  assert.equal(readAuthRevocation({ dbPath, sinceMs: 0, now: NOW + 2 * 86400000 }), null, "old failures beyond 24h are ignored");

  const append = new DatabaseSync(dbPath);
  append.prepare("insert into logs (ts, ts_nanos, level, target, feedback_log_body) values (?, 0, 'INFO', 'feedback_tags', ?)").run(sec(NOW + 4000), recovered);
  append.close();
  assert.equal(readAuthRevocation({ dbPath, sinceMs: NOW, now: NOW + 60000 }), null, "a later recovery clears it");

  // 4. Missing database throws so the caller can skip without marking.
  assert.throws(() => readAuthRevocation({ dbPath: path.join(dir, "missing.sqlite"), sinceMs: NOW }));
} finally {
  fs.rmSync(dir, { recursive: true, force: true });
}

// Online check: token_revoked means sign in again, not "service unavailable".
const usageRevoked = responseError({ status: 401, data: { error: { code: "token_revoked" } } }, false, NOW);
assert.equal(usageRevoked.code, "reauth");
assert.equal(usageRevoked.message, AUTH_REVOKED_REASON);
assert.equal(responseError({ status: 401, data: { error: "token_revoked" } }, true, NOW).code, "reauth");
assert.equal(responseError({ status: 401, data: { error: { code: "token_expired" } } }, false, NOW).code, "http", "plain expiry is renewed, not reauth");
assert.equal(responseError({ status: 503, data: {} }, false, NOW).code, "http");

// The reason is shown through t(), so it needs a translation.
assert.ok(Object.hasOwn(english, AUTH_REVOKED_REASON), "English translation for the revoked reason");

// 5. The poller must not be gated to Windows only.
const main = fs.readFileSync(path.join(__dirname, "../src/main.js"), "utf8");
const poller = main.match(/function startAuthRevocationPolling\(\) \{[\s\S]*?\n\}/)?.[0] ?? "";
assert.ok(poller, "startAuthRevocationPolling exists");
assert.ok(!/isMac/.test(poller), "revocation polling runs on macOS too");
assert.match(main, /startAuthRevocationPolling\(\);/, "polling is started");
assert.ok(!/writeTextAtomic|atomicWriteAuth|renew/.test(main.match(/async function checkActiveAuthRevocation[\s\S]*?\n\}/)?.[0] ?? "x"),
  "revocation check never writes auth.json or refreshes tokens");

console.log("auth revocation validation passed");
