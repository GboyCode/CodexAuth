const { normalizeBucket, combineBuckets, normalizeResetCredits, numberOrNull } = require("../quota/local-records");
const storage = require("./files");
const locations = require("./paths");

function extractCodexLogMessage(body) {
  const text = String(body ?? "");
  const markers = ["Received message ", "websocket event: "];
  for (const marker of markers) {
    const markerIndex = text.indexOf(marker);
    if (markerIndex < 0) continue;
    const jsonText = text.slice(markerIndex + marker.length).trim();
    try {
      return JSON.parse(jsonText);
    } catch {
      const first = jsonText.indexOf("{");
      const last = jsonText.lastIndexOf("}");
      if (first >= 0 && last > first) {
        try {
          return JSON.parse(jsonText.slice(first, last + 1));
        } catch {
          return null;
        }
      }
    }
  }
  return null;
}

function quotaFromUsageLimitMessage(message, timestampSeconds) {
  if (message?.type !== "error" || message?.error?.type !== "usage_limit_reached") return null;
  const headers = Object.fromEntries(Object.entries(message.headers ?? {}).map(([key, value]) => [key.toLowerCase(), value]));
  const numberHeader = (values, key) => numberOrNull(values[key]);
  const boolHeader = (values, key) => {
    const value = values[key];
    if (value === true || value === "true") return true;
    if (value === false || value === "false") return false;
    return null;
  };
  const checkedAt = new Date(timestampSeconds * 1000).toISOString();
  const primaryResetAt =
    numberHeader(headers, "x-codex-primary-reset-at") ??
    (numberHeader(headers, "x-codex-primary-reset-after-seconds")
      ? timestampSeconds + numberHeader(headers, "x-codex-primary-reset-after-seconds")
      : null);
  const secondaryResetAt =
    numberHeader(headers, "x-codex-secondary-reset-at") ??
    (numberHeader(headers, "x-codex-secondary-reset-after-seconds")
      ? timestampSeconds + numberHeader(headers, "x-codex-secondary-reset-after-seconds")
      : null);
  const planType = headers["x-codex-plan-type"] ?? message.error?.plan_type ?? null;
  const bucket = normalizeBucket({
    plan_type: planType,
    primary: {
      used_percent: numberHeader(headers, "x-codex-primary-used-percent"),
      window_minutes: numberHeader(headers, "x-codex-primary-window-minutes"),
      resets_at: primaryResetAt,
    },
    secondary: {
      used_percent: numberHeader(headers, "x-codex-secondary-used-percent"),
      window_minutes: numberHeader(headers, "x-codex-secondary-window-minutes"),
      resets_at: secondaryResetAt,
    },
    credits: {
      hasCredits: boolHeader(headers, "x-codex-credits-has-credits"),
      unlimited: boolHeader(headers, "x-codex-credits-unlimited"),
      balance: numberHeader(headers, "x-codex-credits-balance"),
    },
  }, checkedAt);
  return {
    ...bucket,
    source: "local-error",
    error: "Codex 返回 usage_limit_reached；未记录的额度窗口保持未知。",
  };
}

function quotaFromCodexRateLimitsMessage(message, timestampSeconds) {
  if (message?.type !== "codex.rate_limits" || !message.rate_limits) return null;
  const checkedAt = new Date(timestampSeconds * 1000).toISOString();
  return normalizeBucket(
    {
      ...message.rate_limits,
      plan_type: message.plan_type ?? message.rate_limits?.plan_type ?? null,
      credits: message.credits ?? message.rate_limits?.credits,
      rateLimitResetCredits: message.rateLimitResetCredits ?? message.rate_limit_reset_credits,
    },
    checkedAt
  );
}

async function readQuotaLog(options, marker, parse, allBuckets) {
  const sinceMs = options.since ? new Date(options.since).getTime() : null;
  const effectiveSinceSeconds = Number.isFinite(sinceMs)
    ? Math.floor(sinceMs / 1000)
    : Math.floor(Date.now() / 1000) - 14 * 24 * 60 * 60;
  const accountFilter = normalizeAccountFilter(options.accountIdentity);
  if (!(await storage.pathExists(locations.logsDbPath()))) return null;
  let DatabaseSync;
  try {
    ({ DatabaseSync } = require("node:sqlite"));
  } catch {
    return null;
  }

  let db;
  try {
    db = new DatabaseSync(locations.logsDbPath(), { readOnly: true });
    const rows = db.prepare("select ts, feedback_log_body from logs where ts >= ? and feedback_log_body like ? order by ts desc, id desc limit 1000")
      .all(effectiveSinceSeconds, marker);
    const buckets = [];
    for (const row of filterRowsByAccount(rows, accountFilter)) {
      const quota = parse(extractCodexLogMessage(row.feedback_log_body), row.ts);
      if (!quota) continue;
      if (!allBuckets) return quota;
      buckets.push(quota);
    }
    return allBuckets ? combineBuckets(buckets) : null;
  } catch {
    return null;
  } finally {
    try { db?.close(); } catch { /* Optional local quota source. */ }
  }
}

function readLatestSqliteRateLimitQuota(options = {}) {
  return readQuotaLog(options, "%codex.rate_limits%", quotaFromCodexRateLimitsMessage, true);
}

function readLatestUsageLimitQuota(options = {}) {
  return readQuotaLog(options, "%usage_limit_reached%", quotaFromUsageLimitMessage, false);
}

function readResetLog(scope, since) {
  let db;
  try {
    const {DatabaseSync}=require("node:sqlite");db=new DatabaseSync(locations.logsDbPath(),{readOnly:true});
    const rows=db.prepare("select ts, feedback_log_body from logs where ts >= ? and (feedback_log_body like '%rateLimitResetCredits%' or feedback_log_body like '%rate_limit_reset_credits%') order by ts desc, id desc limit 100").all(Math.floor(since/1000));
    const filter=normalizeAccountFilter(scope.account);
    for(const row of rows){
      const fields=parseLogKeyValues(row.feedback_log_body);
      if(responseEventAccountMatch({accountId:fields["user.account_id"],email:fields["user.email"]},filter)!=="match" || !fields["user.account_id"])continue;
      const message=extractCodexLogMessage(row.feedback_log_body);
      if(!["codex.rate_limits","account/rateLimits/updated"].includes(message?.type??message?.method))continue;
      const data=message.params??message;
      const result=normalizeResetCredits(data.rateLimitResetCredits??data.rate_limit_reset_credits,new Date(row.ts*1000).toISOString());
      if(result)return result;
    }
  }catch{/* an absent local reset record means unknown, never zero */}
  finally{db?.close();}
  return null;
}

function parseLogKeyValues(text) {
  const fields = {};
  const source = String(text ?? "");
  const pattern = /\b([A-Za-z0-9_.-]+)=(?:"((?:\\.|[^"\\])*)"|([^\s]+))/g;
  let match;
  while ((match = pattern.exec(source))) {
    const raw = match[2] ?? match[3] ?? "";
    fields[match[1]] = match[2] === undefined ? raw : raw.replace(/\\"/g, '"').replace(/\\\\/g, "\\");
  }
  return fields;
}

function normalizeAccountFilter(identity) {
  const ids = new Set();
  const emails = new Set();
  for (const value of [identity?.userId, identity?.accountUserId, identity?.chatgptUserId, identity?.subject]) {
    const text = typeof value === "string" ? value.trim().toLowerCase() : "";
    if (text) ids.add(text);
  }
  const email = typeof identity?.email === "string" ? identity.email.trim().toLowerCase() : "";
  if (email) emails.add(email);
  return ids.size || emails.size ? { ids, emails } : null;
}

function responseEventAccountMatch(event, accountFilter) {
  if (!accountFilter) return "match";
  const accountId = typeof event?.accountId === "string" ? event.accountId.trim().toLowerCase() : "";
  const email = typeof event?.email === "string" ? event.email.trim().toLowerCase() : "";
  if (!accountId && !email) return "unknown";
  if (accountId && accountFilter.ids.has(accountId)) return "match";
  if (email && accountFilter.emails.has(email)) return "match";
  return "mismatch";
}

function filterRowsByAccount(rows, accountFilter) {
  if (!accountFilter) return rows;
  const parsed = rows.map((row) => {
    const fields = parseLogKeyValues(row?.feedback_log_body);
    return {
      row,
      accountId: fields["user.account_id"] || null,
      email: fields["user.email"] || null,
    };
  });
  const hasTaggedRows = parsed.some((entry) => entry.accountId || entry.email);
  if (!hasTaggedRows) return rows;
  return parsed
    .filter((entry) => responseEventAccountMatch(entry, accountFilter) === "match")
    .map((entry) => entry.row);
}

module.exports = { readLatestSqliteRateLimitQuota, readLatestUsageLimitQuota, readResetLog };
