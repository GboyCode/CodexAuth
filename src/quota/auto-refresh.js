// Low-frequency, staggered background quota refresh + reset-boundary recheck.
// Designed to keep backup & macOS active quotas fresh without bursting same-IP requests.

const DEFAULT_POLL_INTERVAL_MS = 30 * 60 * 1000;
const DEFAULT_STALE_AGE_MS = 15 * 60 * 1000;
const DEFAULT_INITIAL_DELAY_MS = 120 * 1000;
const DEFAULT_RESET_GRACE_MIN_MS = 30 * 1000;
const DEFAULT_RESET_GRACE_MAX_MS = 90 * 1000;
const DEFAULT_STAGGER_MIN_MS = 3000;
const DEFAULT_STAGGER_MAX_MS = 8000;
const DEFAULT_RATE_LIMIT_BACKOFF_MS = 30 * 60 * 1000;
const MAX_TIMEOUT_MS = 2147483000;

function hasResetPassed(snapshot, now) {
  if (!snapshot) return false;
  const checkedAt = Date.parse(snapshot.checkedAt);
  const windows = [snapshot.session, snapshot.weekly].filter(Boolean);
  return windows.some((win) => {
    const resetsAtMs = Number(win.resetsAt) * 1000;
    if (!Number.isFinite(resetsAtMs) || resetsAtMs <= 0) return false;
    if (resetsAtMs > now) return false;
    // Only recheck if the last snapshot was taken before the reset boundary.
    return !Number.isFinite(checkedAt) || checkedAt < resetsAtMs;
  });
}

function accountNeedsQuotaRefresh(account, now, maxAgeMs) {
  if (!account || account.needsReauth) return false;
  const retryAt = Number(account.onlineQuotaStatus?.retryAt);
  if (Number.isFinite(retryAt) && retryAt > now) return false;
  const snapshot = account.quotaSnapshot;
  if (!snapshot) return true;
  if (hasResetPassed(snapshot, now)) return true;
  const checkedAt = Date.parse(snapshot.checkedAt);
  if (!Number.isFinite(checkedAt)) return true;
  return now - checkedAt >= maxAgeMs;
}

function earliestUpcomingResetMs(accounts, now) {
  let earliest = null;
  for (const account of accounts ?? []) {
    if (!account || account.needsReauth) continue;
    const snapshot = account.quotaSnapshot;
    if (!snapshot) continue;
    for (const win of [snapshot.session, snapshot.weekly]) {
      if (!win) continue;
      const used = Number(win.usedPercent);
      const resetsAtMs = Number(win.resetsAt) * 1000;
      if (!Number.isFinite(resetsAtMs) || resetsAtMs <= now) continue;
      if (Number.isFinite(used) && used <= 0) continue;
      if (earliest === null || resetsAtMs < earliest) earliest = resetsAtMs;
    }
  }
  return earliest;
}

function createAutoQuotaRefresher(deps) {
  const now = deps.now ?? Date.now;
  const random = deps.random ?? Math.random;
  const sleep = deps.sleep ?? ((ms) => new Promise((resolve) => setTimeout(resolve, ms)));
  const pollIntervalMs = deps.pollIntervalMs ?? DEFAULT_POLL_INTERVAL_MS;
  const initialDelayMs = deps.initialDelayMs ?? DEFAULT_INITIAL_DELAY_MS;
  const resetGraceMinMs = deps.resetGraceMinMs ?? DEFAULT_RESET_GRACE_MIN_MS;
  const resetGraceMaxMs = deps.resetGraceMaxMs ?? DEFAULT_RESET_GRACE_MAX_MS;
  const staggerMinMs = deps.staggerMinMs ?? DEFAULT_STAGGER_MIN_MS;
  const staggerMaxMs = deps.staggerMaxMs ?? DEFAULT_STAGGER_MAX_MS;
  const rateLimitBackoffMs = deps.rateLimitBackoffMs ?? DEFAULT_RATE_LIMIT_BACKOFF_MS;

  let enabled = false;
  let stopped = false;
  let inFlight = false;
  let generation = 0;
  let pollTimer = null;
  let initialTimer = null;
  let resetTimer = null;
  let wakeTimer = null;
  let globalBackoffUntil = 0;

  const jitter = (min, max) => Math.round(min + random() * Math.max(0, max - min));

  function clearTimers() {
    if (pollTimer) { clearInterval(pollTimer); pollTimer = null; }
    if (initialTimer) { clearTimeout(initialTimer); initialTimer = null; }
    if (resetTimer) { clearTimeout(resetTimer); resetTimer = null; }
    if (wakeTimer) { clearTimeout(wakeTimer); wakeTimer = null; }
  }

  async function scheduleNextReset() {
    if (resetTimer) { clearTimeout(resetTimer); resetTimer = null; }
    if (!enabled || stopped) return;
    let list;
    try { list = await deps.listAccounts(); } catch { return; }
    if (!enabled || stopped) return;
    const currentNow = now();
    const earliest = earliestUpcomingResetMs(list?.accounts, currentNow);
    if (earliest === null) return;
    const delay = Math.min(MAX_TIMEOUT_MS, Math.max(5000, earliest - currentNow + jitter(resetGraceMinMs, resetGraceMaxMs)));
    resetTimer = setTimeout(() => {
      resetTimer = null;
      runPass({ maxAgeMs: pollIntervalMs, reason: "reset-boundary" }).catch(() => {});
    }, delay);
    resetTimer.unref?.();
  }

  async function runPass({ maxAgeMs = pollIntervalMs, reason = "poll" } = {}) {
    if (!enabled || stopped || inFlight) return { ran: false, refreshed: 0 };
    if (now() < globalBackoffUntil) return { ran: false, refreshed: 0, backoff: true };
    if (deps.isBusy?.()) return { ran: false, refreshed: 0, busy: true };

    const myGen = generation;
    inFlight = true;
    let refreshed = 0;
    let checked = 0;
    try {
      const list = await deps.listAccounts();
      if (!enabled || stopped || myGen !== generation) return { ran: false, refreshed: 0 };
      const accounts = Array.isArray(list?.accounts) ? list.accounts : [];
      const activeId = list?.activeAccountId ?? null;
      const targets = accounts.filter((account) => {
        const isActive = account.id === activeId;
        if (isActive && !deps.canRefreshActive?.()) return false;
        return accountNeedsQuotaRefresh(account, now(), maxAgeMs);
      });

      for (let i = 0; i < targets.length; i++) {
        if (!enabled || stopped || myGen !== generation || now() < globalBackoffUntil) break;
        if (deps.isBusy?.()) break;
        if (i > 0) {
          const delay = staggerMaxMs > 0 ? jitter(staggerMinMs, staggerMaxMs) : 0;
          if (delay > 0) await sleep(delay);
          if (!enabled || stopped || myGen !== generation) break;
        }
        const account = targets[i];
        const isActive = account.id === activeId;
        checked++;
        try {
          const result = isActive
            ? await deps.refreshActiveAccount(account.id, { reason })
            : await deps.refreshBackupAccount(account.id, { reason });
          if (result?.refreshed) refreshed++;
          if (result?.httpStatus === 429) {
            globalBackoffUntil = now() + rateLimitBackoffMs;
            break;
          }
        } catch {
          // Best-effort background refresh; never interrupt normal usage.
        }
      }
      return { ran: true, checked, refreshed };
    } finally {
      inFlight = false;
      if (enabled && !stopped) scheduleNextReset().catch(() => {});
    }
  }

  function configure(nextEnabled) {
    const flag = nextEnabled === true;
    if (flag === enabled && !stopped) return;
    enabled = flag;
    generation++;
    clearTimers();
    if (!enabled || stopped) return;
    pollTimer = setInterval(() => {
      runPass({ maxAgeMs: pollIntervalMs, reason: "poll" }).catch(() => {});
    }, pollIntervalMs);
    pollTimer.unref?.();
    if (initialDelayMs > 0) {
      initialTimer = setTimeout(() => {
        initialTimer = null;
        runPass({ maxAgeMs: pollIntervalMs, reason: "startup-deferred" }).catch(() => {});
      }, initialDelayMs);
      initialTimer.unref?.();
    }
    scheduleNextReset().catch(() => {});
  }

  function onWake() {
    if (!enabled || stopped) return;
    if (wakeTimer) clearTimeout(wakeTimer);
    wakeTimer = setTimeout(() => {
      wakeTimer = null;
      runPass({ maxAgeMs: pollIntervalMs, reason: "wake" }).catch(() => {});
    }, 10000);
    wakeTimer.unref?.();
  }

  function stop() {
    stopped = true;
    enabled = false;
    generation++;
    clearTimers();
  }

  return {
    configure,
    runNow: (options = {}) => runPass({ maxAgeMs: options.maxAgeMs ?? DEFAULT_STALE_AGE_MS, reason: options.reason ?? "on-demand" }),
    onWake,
    scheduleNextReset,
    stop,
    isEnabled: () => enabled,
  };
}

module.exports = {
  createAutoQuotaRefresher,
  accountNeedsQuotaRefresh,
  hasResetPassed,
  earliestUpcomingResetMs,
  DEFAULT_POLL_INTERVAL_MS,
  DEFAULT_STALE_AGE_MS,
};
