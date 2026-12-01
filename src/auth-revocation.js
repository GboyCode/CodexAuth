// Detects a revoked Codex sign-in from Codex's own local log database.
//
// Codex records auth failures as `feedback_tags` rows, for example:
//   auth_error="401" auth_error_code="token_revoked" auth_recovery_followup_success="false"
//   auth_recovery_phase="refresh_token" auth_recovery_outcome="recovery_failed_permanent"
// and later successes as auth_recovery_outcome="recovery_succeeded".
// These rows carry no account identity, so callers must only apply a result to
// the sign-in that was live after `sinceMs` (the current auth.json).

const REVOKED_ERROR_CODES = new Set([
  "token_revoked",
  "refresh_token_reused",
  "refresh_token_invalidated",
  "refresh_token_expired",
  "invalid_grant",
]);
const MAX_LOOKBACK_MS = 24 * 3600000;
const MAX_ROWS = 2000;
const AUTH_REVOKED_REASON = "官方已吊销此登录凭证，请在 Codex 中重新登录。";

function authLogField(body, name) {
  const match = String(body ?? "").match(new RegExp(`(?:^|[\\s{,])${name}="([^"]*)"`));
  return match ? match[1] : null;
}

// "failure" only for outcomes Codex itself could not recover from. A bare 401
// without a follow-up result is still being recovered and is ignored.
function classifyAuthLogRow(body) {
  const outcome = authLogField(body, "auth_recovery_outcome");
  if (outcome === "recovery_failed_permanent") return { kind: "failure", code: authLogField(body, "auth_error_code") || outcome };
  if (outcome === "recovery_succeeded") return { kind: "success" };
  const code = authLogField(body, "auth_error_code");
  if (code && REVOKED_ERROR_CODES.has(code) && authLogField(body, "auth_recovery_followup_success") === "false") {
    return { kind: "failure", code };
  }
  return null;
}

function rowTimeMs(row) {
  const seconds = Number(row?.ts);
  if (!Number.isFinite(seconds)) return NaN;
  const nanos = Number(row?.ts_nanos);
  return seconds * 1000 + (Number.isFinite(nanos) ? Math.floor(nanos / 1e6) : 0);
}

// Rows must be in ascending log order. Returns the unrecovered failure, if the
// last auth event after `sinceMs` is one.
function latestAuthRevocation(rows, sinceMs) {
  let failure = null;
  for (const row of rows ?? []) {
    const at = rowTimeMs(row);
    if (!Number.isFinite(at) || at <= sinceMs) continue;
    const event = classifyAuthLogRow(row.feedback_log_body);
    if (!event) continue;
    // Keep the first failure of an unrecovered streak as the time it started.
    failure = event.kind === "success" ? null : (failure ?? { at, code: event.code });
  }
  return failure;
}

function readAuthRevocation({ dbPath, sinceMs, now = Date.now(), DatabaseSync = require("node:sqlite").DatabaseSync }) {
  const since = Math.max(Number(sinceMs) || 0, now - MAX_LOOKBACK_MS);
  let db;
  try {
    db = new DatabaseSync(dbPath, { readOnly: true });
    try { db.exec("PRAGMA busy_timeout=1000"); } catch { /* Best-effort for mock DBs. */ }
    const rows = db.prepare(`select ts, ts_nanos, feedback_log_body from logs
      where ts >= ? and (feedback_log_body like '%auth_recovery_outcome="recovery_%'
        or (feedback_log_body like '%auth_error_code="%' and feedback_log_body not like '%auth_error_code=""%'))
      order by ts desc, ts_nanos desc, id desc limit ${MAX_ROWS}`).all(Math.floor(since / 1000));
    return latestAuthRevocation(rows.reverse(), since);
  } finally {
    db?.close();
  }
}

module.exports = {
  AUTH_REVOKED_REASON,
  REVOKED_ERROR_CODES,
  classifyAuthLogRow,
  latestAuthRevocation,
  readAuthRevocation,
};
