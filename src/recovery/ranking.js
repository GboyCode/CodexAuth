const { normalizePlanType } = require("../quota/token-math");
const MAX_SNAPSHOT_AGE_MS = 7 * 24 * 60 * 60 * 1000;
const MIN_REMAINING_PERCENT = 2;
const UNKNOWN_RESET_RETRY_MS = 30 * 60 * 1000;

function windowScore(window, now) {
  if (!window || typeof window.usedPercent !== "number" || !Number.isFinite(window.usedPercent)) return null;
  const reset = Number(window.resetsAt) * 1000;
  if (!Number.isFinite(reset) || reset <= 0 || window.usedPercent < 0 || window.usedPercent > 100) return null;
  if (reset <= now) {
    // This is a candidate estimate only. Recovery verifies the actual signed-in
    // account and live availability before submitting any continuation prompt.
    const duration = Number(window.windowMinutes) * 60000;
    const nextReset = Number.isFinite(duration) && duration > 0
      ? reset + (Math.floor((now - reset) / duration) + 1) * duration : Infinity;
    return { remaining: 100, reset: nextReset, inferred: true };
  }
  return { remaining: 100 - window.usedPercent, reset, inferred: false };
}

function accountPlan(account) {
  return normalizePlanType(account.identity?.planType) || normalizePlanType(account.quotaSnapshot?.planType);
}

function accountPriority(account) {
  const quota = account.quotaSnapshot;
  const plan = accountPlan(account);
  if (plan === "plus") return 0;
  if (plan === "business") {
    if ([quota?.session, quota?.weekly].some((window) => Number(window?.windowMinutes) === 300)) return 1;
    // Only a recorded weekly-only snapshot establishes the absence of a 5h limit.
    // Missing/unknown window metadata must not be mistaken for this plan variant.
    if (quota?.session === null && Number(quota?.weekly?.windowMinutes) >= 10080) return 2;
    return 3;
  }
  return 4;
}

function quotaExclusion(account, usage, confirmedAt) {
  const matched = account?.identity?.userId && usage?.accountId === account.identity.userId
    && usage.ordinaryUsageAllowed === false;
  const buckets = matched ? Object.values(usage.rateLimitsByLimitId ?? {}) : [];
  if (!buckets.length && matched && usage.rateLimits) buckets.push(usage.rateLimits);
  const live = buckets.flatMap((bucket) => [bucket?.primary, bucket?.secondary]).filter(Boolean);
  const windows = live.length ? live : [account?.quotaSnapshot?.session, account?.quotaSnapshot?.weekly].filter(Boolean);
  const depleted = windows.filter((window) => typeof window.usedPercent === "number"
    && window.usedPercent >= 100 - MIN_REMAINING_PERCENT);
  // If the counters lag behind the failure, the exhausted window is ambiguous.
  // Wait for all recorded windows rather than guess that only the 5h limit hit.
  const relevant = depleted.length ? depleted : windows;
  const resets = relevant.map((window) => Number(window.resetsAt) * 1000);
  const retryAt = resets.length && resets.every((reset) => Number.isFinite(reset) && reset > confirmedAt)
    ? Math.max(...resets) : null;
  return { confirmedAt, retryAt };
}

function isAccountExcluded(account, excluded, now) {
  if (!excluded) return false;
  // Migrate the old 30-minute timestamps using their original observation time.
  const record = typeof excluded === "number" ? quotaExclusion(account, null, excluded - 30 * 60 * 1000) : excluded;
  const quota = account.quotaSnapshot;
  const checkedAt = Date.parse(quota?.checkedAt);
  const windows = [quota?.session, quota?.weekly].filter(Boolean);
  const fresh = quota?.schemaVersion === 2 && ["local", "local-desktop", "online-account"].includes(quota.source)
    && Number.isFinite(checkedAt) && checkedAt > record.confirmedAt && checkedAt <= now
    && windows.length > 0 && windows.every((window) => {
      const observedAt = Date.parse(window.checkedAt ?? quota.checkedAt);
      return observedAt > record.confirmedAt && observedAt <= now;
    });
  const recovered = fresh && quota.allowed !== false && quota.limitReached !== true && windows.length > 0 && windows.every((window) => {
      const score = windowScore(window, now);
      const observedAt = Date.parse(window.checkedAt ?? quota.checkedAt);
      return score && !score.inferred && score.remaining > MIN_REMAINING_PERCENT && observedAt > record.confirmedAt;
    });
  if (recovered) return false;
  // A newly observed depleted window can move the reset in either direction.
  // Inferred balances alone cannot clear or shorten a confirmed exclusion.
  const updatedReset = fresh && windows.some((window) => typeof window.usedPercent === "number"
    && window.usedPercent >= 100 - MIN_REMAINING_PERCENT)
    ? quotaExclusion(account, null, record.confirmedAt).retryAt : null;
  const retryAt = updatedReset ?? record.retryAt ?? (record.confirmedAt + UNKNOWN_RESET_RETRY_MS);
  // Missing reset data is temporary uncertainty, not a permanent ban. Each
  // retry still requires a live account/availability check before continuing.
  return !Number.isFinite(retryAt) || retryAt > now;
}

function rankAccounts(accounts, activeId, excluded = {}, now = Date.now()) {
  return accounts.flatMap((account) => {
    if (account.id === activeId || account.needsReauth || isAccountExcluded(account, excluded[account.id], now)) return [];
    const quota = account.quotaSnapshot;
    const checkedAt = Date.parse(quota?.checkedAt);
    if (Number.isFinite(checkedAt) && checkedAt > now + 60000) return [];
    const raw = [quota?.session, quota?.weekly].filter(Boolean);
    const windows = raw.map((window) => windowScore(window, now));
    // A missing/invalid second window must not turn a known nearly exhausted
    // account into an unknown-quota fallback. Only a valid past reset lifts it.
    if (raw.some((window, index) => typeof window.usedPercent === "number" && Number.isFinite(window.usedPercent)
      && 100 - window.usedPercent <= MIN_REMAINING_PERCENT && !windows[index]?.inferred)) return [];
    // Missing records are common on newly added accounts or another computer.
    // Keep their plan priority; unknown reset times sort last within that group.
    // Missing records never imply available quota.
    const unknownQuota = () => account.identity?.userId ? [{ account,
      priority: accountPriority(account),
      inferred: true, remaining: null, reset: Infinity }] : [];
    if (!quota || quota.source === "unavailable" || !raw.length) return unknownQuota();
    if (quota.schemaVersion !== 2) return [];
    if (!Number.isFinite(checkedAt) || now - checkedAt > MAX_SNAPSHOT_AGE_MS || windows.some((window) => !window)) return unknownQuota();
    return [{ account, priority: accountPriority(account), inferred: windows.some((window) => window.inferred) || now - checkedAt > 86400000,
      remaining: Math.min(...windows.map((window) => window.remaining)),
      reset: Math.min(...windows.map((window) => window.reset)) }];
  }).sort((a, b) => a.priority - b.priority || a.reset - b.reset || b.remaining - a.remaining || a.account.id.localeCompare(b.account.id));
}

module.exports = { rankAccounts, accountPriority, quotaExclusion, isAccountExcluded };
