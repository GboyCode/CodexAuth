const { app } = require("electron");
const fs = require("node:fs/promises");
const path = require("node:path");
const { normalizePlanType } = require("../quota/token-math");
const {
  createRecordCache,
  quotaFromRecords,
  normalizeBucket,
  combineBuckets,
  normalizeResetCredits,
  numberOrNull,
} = require("../quota/local-records");
const { readBrowserResetCredits } = require("../quota/browser-reset-cache");
const quotaCache = require("./quota-cache");
const storage = require("./files");
const locations = require("./paths");

const readRecordFile = createRecordCache({ quotaOnly: true });

async function readLocalRecords(files, since = null) {
  const cutoff=since ? Date.parse(since) : null;
  const records=[];
  records.complete = true;
  for(const file of files) {
    if(Number.isFinite(cutoff) && file.mtimeMs < cutoff) continue;
    try { records.push(await readRecordFile(file)); } catch { records.complete = false; /* surfaced as failedFiles in statistics */ }
  }
  return records;
}

async function readLocalResetCredits(scope, records) {
  const since=Date.parse(scope.since);
  let latest=records.flatMap((r)=>r.resets).filter((r)=>Date.parse(r.checkedAt)>=since)
    .sort((a,b)=>Date.parse(b.checkedAt)-Date.parse(a.checkedAt))[0]??null;
  // Only structured Codex messages with matching account tags are accepted.
  // Assistant/tool transcripts (including quota queries pasted in a chat) are
  // intentionally not a data source for earned-reset balances.
  const fromDb=Number.isFinite(since) ? await quotaCache.localDataCache.cached(`reset:${scope.accountId}:${scope.since}`,async()=>{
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
  }) : null;
  if(fromDb&&(!latest||Date.parse(fromDb.checkedAt)>Date.parse(latest.checkedAt)))latest=fromDb;
  const browser = scope.hasCurrentAuth ? await quotaCache.localDataCache.cached(`browser-reset:${scope.accountId}`, () =>
    readBrowserResetCredits(app.getPath("appData"), scope.account)) : null;
  if (browser && (!latest || Date.parse(browser.checkedAt) > Date.parse(latest.checkedAt))) latest = browser;
  return latest;
}

function rateWindowSeconds(window) {
  const direct = numberOrNull(window?.limit_window_seconds);
  if (Number.isFinite(direct)) return direct;
  const minutes = numberOrNull(window?.window_minutes ?? window?.windowMinutes ?? window?.windowDurationMins);
  return Number.isFinite(minutes) ? minutes * 60 : null;
}

function rateWindowResetsAt(window) {
  const value = numberOrNull(window?.reset_at ?? window?.resets_at ?? window?.resetsAt);
  return Number.isFinite(value) ? value : null;
}

function rateWindowUsedPercent(window) {
  const value = numberOrNull(window?.used_percent ?? window?.usedPercent);
  return Number.isFinite(value) ? Math.max(0, Math.min(100, value)) : null;
}

function rateWindowHasPositiveSpan(window) {
  const seconds = rateWindowSeconds(window);
  return !Number.isFinite(seconds) || seconds > 0;
}

function rateWindowHasDisplayData(window) {
  if (!window || !rateWindowHasPositiveSpan(window)) return false;
  return (
    Number.isFinite(rateWindowUsedPercent(window)) ||
    Number.isFinite(rateWindowSeconds(window)) ||
    Number.isFinite(rateWindowResetsAt(window))
  );
}

function planTypesMatch(left, right) {
  const leftPlan = normalizePlanType(left);
  const rightPlan = normalizePlanType(right);
  return !leftPlan || !rightPlan || leftPlan === rightPlan;
}

async function walkSessionFiles(dir) {
  const result = [];
  async function walk(currentDir) {
    let entries;
    try {
      entries = await fs.readdir(currentDir, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      const fullPath = path.join(currentDir, entry.name);
      if (entry.isDirectory()) {
        await walk(fullPath);
      } else if (entry.isFile() && entry.name.startsWith("rollout-") && /\.jsonl(?:\.gz|\.zst)?$/.test(entry.name)) {
        const stat = await fs.stat(fullPath).catch(() => null);
        result.push({ path: fullPath, mtimeMs: stat?.mtimeMs ?? 0, size: stat?.size ?? 0 });
      }
    }
  }
  await walk(dir);
  if (path.resolve(dir) === path.resolve(locations.sessionsDir())) await walk(path.join(locations.codexDir(), "archived_sessions"));
  return result.sort((a, b) => b.mtimeMs - a.mtimeMs);
}

function quotaFromLocalRateLimits(rateLimits, checkedAt) {
  return normalizeBucket(rateLimits, checkedAt);
}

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
  return quotaFromLocalRateLimits(
    {
      ...message.rate_limits,
      plan_type: message.plan_type ?? message.rate_limits?.plan_type ?? null,
      credits: message.credits ?? message.rate_limits?.credits,
      rateLimitResetCredits: message.rateLimitResetCredits ?? message.rate_limit_reset_credits,
    },
    checkedAt
  );
}

async function readLatestSqliteRateLimitQuota(options = {}) {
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
    const rows = db
      .prepare(
        `select ts, feedback_log_body
         from logs
         where ts >= ? and feedback_log_body like '%codex.rate_limits%'
         order by ts desc, id desc
         limit 1000`
      )
      .all(effectiveSinceSeconds);
    const buckets = [];
    for (const row of filterRowsByAccount(rows, accountFilter)) {
      const quota = quotaFromCodexRateLimitsMessage(extractCodexLogMessage(row.feedback_log_body), row.ts);
      if (quota) buckets.push(quota);
    }
    return combineBuckets(buckets);
  } catch {
    return null;
  } finally {
    try {
      db?.close();
    } catch {
      // Ignore sqlite close errors from a best-effort local log read.
    }
  }
  return null;
}

async function readLatestUsageLimitQuota(options = {}) {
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
    const rows = db
      .prepare(
        `select ts, feedback_log_body
         from logs
         where ts >= ? and feedback_log_body like '%usage_limit_reached%'
         order by ts desc, id desc
         limit 1000`
      )
      .all(effectiveSinceSeconds);
    for (const row of filterRowsByAccount(rows, accountFilter)) {
      const quota = quotaFromUsageLimitMessage(extractCodexLogMessage(row.feedback_log_body), row.ts);
      if (quota) return quota;
    }
  } catch {
    return null;
  } finally {
    try {
      db?.close();
    } catch {
      // Ignore sqlite close errors from a best-effort local log read.
    }
  }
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

async function readLatestLocalQuota(options = {}) {
  const files = options.files ?? await walkSessionFiles(locations.sessionsDir());
  const records = options.records ?? await readLocalRecords(files, options.since);
  return quotaFromRecords(records, options.since);
}

module.exports = {
  readLocalRecords,
  readLocalResetCredits,
  rateWindowHasDisplayData,
  planTypesMatch,
  walkSessionFiles,
  readLatestSqliteRateLimitQuota,
  readLatestUsageLimitQuota,
  readLatestLocalQuota,
};
