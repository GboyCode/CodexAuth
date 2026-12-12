const { app } = require("electron");
const { normalizePlanType } = require("../quota/token-math");
const {
  createRecordCache,
  quotaFromRecords,
  numberOrNull,
} = require("../quota/local-records");
const { readBrowserResetCredits } = require("../quota/browser-reset-cache");
const quotaCache = require("./quota-cache");
const locations = require("./paths");
const logs = require("./quota-logs");
const sessions = require("./session-files");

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
  const fromDb = Number.isFinite(since) ? await quotaCache.localDataCache.cached(
    "reset:" + scope.accountId + ":" + scope.since, () => logs.readResetLog(scope, since)) : null;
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

async function readLatestLocalQuota(options = {}) {
  const files = options.files ?? await sessions.walkSessionFiles(locations.sessionsDir());
  const records = options.records ?? await readLocalRecords(files, options.since);
  return quotaFromRecords(records, options.since);
}

module.exports = {
  readLocalRecords,
  readLocalResetCredits,
  rateWindowHasDisplayData,
  planTypesMatch,
  readLatestLocalQuota,
};
