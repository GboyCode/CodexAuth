const { normalizeBucket, normalizeResetCredits } = require("./local-records");
const { OnlineError } = require("./online-http");
const RENEW_AGE_MS = 7 * 86400000;
const SOURCE = "online-account";
const numeric = (n) => typeof n === "number" && Number.isFinite(n) ? n : null;

function normalizeOnlineWindow(raw, now) {
  if (raw == null) return null;
  if (typeof raw !== "object" || Array.isArray(raw)) {
    return { used_percent: null, window_minutes: null, resets_at: null };
  }
  const used = numeric(raw.used_percent ?? raw.usedPercent);
  const seconds = numeric(raw.limit_window_seconds);
  const minutes = numeric(raw.windowDurationMins ?? raw.window_minutes) ?? (seconds !== null && seconds > 0 ? seconds / 60 : null);
  const after = numeric(raw.reset_after_seconds);
  return { used_percent: used !== null && used >= 0 && used <= 100 ? used : null,
    window_minutes: minutes !== null && minutes > 0 ? minutes : null,
    resets_at: numeric(raw.reset_at ?? raw.resets_at ?? raw.resetsAt) ?? (after !== null && after >= 0 ? Math.floor(now / 1000) + after : null) };
}

function parseUsage(data, accountId, now = Date.now()) {
  if (!data || typeof data !== "object" || Array.isArray(data)) throw new OnlineError("schema", "官方额度响应格式无法识别。");
  const returnedId = data.account_id ?? data.accountId;
  if (returnedId && returnedId !== accountId) throw new OnlineError("identity", "额度响应的工作区与保存账号不一致。");
  const checkedAt = new Date(now).toISOString();
  const bucket = (raw, id, label, feature) => {
    if (!raw || typeof raw !== "object") return null;
    const primary = normalizeOnlineWindow(raw.primary_window ?? raw.primary, now);
    const secondary = normalizeOnlineWindow(raw.secondary_window ?? raw.secondary, now);
    const result = normalizeBucket({ ...raw, primary, secondary, limit_id: id, limit_name: label ?? id,
      plan_type: data.plan_type ?? data.planType }, checkedAt);
    // Preserve malformed present windows as unknown. They must not disappear
    // into an apparently valid weekly-only allowance.
    const unknownWindow = [primary, secondary].filter(Boolean).some((w) => w.used_percent === null || w.resets_at === null || w.window_minutes === null)
      || (raw.allowed != null && typeof raw.allowed !== "boolean") || (raw.limit_reached != null && typeof raw.limit_reached !== "boolean");
    return { ...result, source: SOURCE, allowed: typeof raw.allowed === "boolean" ? raw.allowed : null,
      limitReached: typeof raw.limit_reached === "boolean" ? raw.limit_reached : null, unknownWindow,
      meteredFeature: typeof feature === "string" ? feature : null };
  };
  const map = data.rateLimitsByLimitId ?? data.rate_limits_by_limit_id;
  let primary = bucket(data.rate_limit ?? data.rateLimits ?? map?.codex, "codex");
  const additional = [];
  if (map && typeof map === "object" && !Array.isArray(map)) {
    for (const [id, raw] of Object.entries(map)) {
      if (id === "codex") continue;
      if (!raw || typeof raw !== "object" || Array.isArray(raw)) throw new OnlineError("schema", "官方额外额度池格式无法识别。");
      additional.push(bucket(raw, id, raw.limit_name ?? raw.limitName));
    }
  }
  if (data.additional_rate_limits != null && !Array.isArray(data.additional_rate_limits)) throw new OnlineError("schema", "官方额外额度池格式无法识别。");
  for (const raw of Array.isArray(data.additional_rate_limits) ? data.additional_rate_limits : []) {
    if (!raw || typeof raw !== "object") throw new OnlineError("schema", "官方额外额度池格式无法识别。");
    const id = raw.metered_feature ?? raw.limit_id ?? raw.limit_name;
    const extra = bucket(raw.rate_limit, id, raw.limit_name, raw.metered_feature);
    if (typeof id !== "string" || !id || !extra) throw new OnlineError("schema", "官方额外额度池数据不完整。");
    additional.push(extra);
  }
  if (!primary) throw new OnlineError("schema", "官方响应缺少普通 Codex 额度，暂不能确认可用。");
  const resetRaw = data.rate_limit_reset_credits ?? data.rateLimitResetCredits;
  const resetCredits = numeric(resetRaw?.available_count ?? resetRaw?.availableCount) === null ? null : normalizeResetCredits(resetRaw, checkedAt);
  return { ...primary, schemaVersion: 2, accountId, additional: additional.filter(Boolean),
    credits: data.credits ? normalizeBucket({ credits: data.credits }, checkedAt).credits : primary.credits,
    resetCredits: resetCredits ? { ...resetCredits, source: SOURCE } : null };
}

function availability(quota, now = Date.now()) {
  // Conservatively check all returned Codex model pools: a task may retain a
  // model whose pool differs from the main allowance. Never infer a reset.
  const buckets = [quota, ...(quota?.additional ?? [])].filter(Boolean);
  if (!buckets.length) return null;
  let unknown = false;
  for (const bucket of buckets) {
    if (bucket.allowed === false || bucket.limitReached === true) return false;
    const windows = [bucket.session, bucket.weekly].filter(Boolean);
    if (!windows.length || bucket.unknownWindow) unknown = true;
    for (const window of windows) {
      if (numeric(window.usedPercent) === null || numeric(window.resetsAt) === null || window.resetsAt * 1000 <= now) unknown = true;
      else if (window.usedPercent >= 98) return false;
    }
  }
  return unknown ? null : true;
}

function shouldRenew(auth, now) {
  let exp = null;
  try { exp = numeric(JSON.parse(Buffer.from(auth.tokens.access_token.split(".")[1], "base64url")).exp); } catch { /* Unknown expiry: let service validate it. */ }
  const last = Date.parse(auth.last_refresh);
  return (exp !== null && exp * 1000 <= now + 5 * 60000) || !Number.isFinite(last) || now - last >= RENEW_AGE_MS;
}

module.exports = { SOURCE, parseUsage, availability, shouldRenew };
