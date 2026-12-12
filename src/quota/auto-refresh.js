// Per-account randomized, staggered background quota refresh + reset-boundary recheck.
// Each account runs on its own 1-2 hour random cadence spaced away from every other account
// so background checks never cluster into synchronized same-IP waves.

const { accountNeedsQuotaRefresh, hasResetPassed, earliestUpcomingResetMs, earliestAccountResetMs,
  spaceApart, retryDelay, backoffDeadline } = require("./refresh-policy");
const DEFAULT_MIN_INTERVAL_MS = 60 * 60 * 1000;
const DEFAULT_MAX_INTERVAL_MS = 120 * 60 * 1000;
const DEFAULT_POLL_INTERVAL_MS = DEFAULT_MIN_INTERVAL_MS;
const DEFAULT_MIN_ACCOUNT_GAP_MS = 5 * 60 * 1000;
const DEFAULT_STALE_AGE_MS = 15 * 60 * 1000;
const DEFAULT_INITIAL_DELAY_MS = 120 * 1000;
const DEFAULT_WAKE_DELAY_MIN_MS = 30 * 1000;
const DEFAULT_WAKE_DELAY_MAX_MS = 90 * 1000;
const DEFAULT_RESET_GRACE_MIN_MS = 30 * 1000;
const DEFAULT_RESET_GRACE_MAX_MS = 90 * 1000;
const DEFAULT_STAGGER_MIN_MS = 3000;
const DEFAULT_STAGGER_MAX_MS = 8000;
const DEFAULT_RATE_LIMIT_BACKOFF_MS = 30 * 60 * 1000;
const MAX_TIMEOUT_MS = 2147483000;

function createAutoQuotaRefresher(deps) {
  const now = deps.now ?? Date.now;
  const random = deps.random ?? Math.random;
  const sleep = deps.sleep ?? ((ms) => new Promise((resolve) => setTimeout(resolve, ms)));
  const setTimer = deps.setTimeout ?? setTimeout;
  const clearTimer = deps.clearTimeout ?? clearTimeout;
  const minIntervalMs = deps.minIntervalMs ?? deps.pollIntervalMs ?? DEFAULT_MIN_INTERVAL_MS;
  const maxIntervalMs = Math.max(minIntervalMs, deps.maxIntervalMs ?? DEFAULT_MAX_INTERVAL_MS);
  const minAccountGapMs = deps.minAccountGapMs ?? DEFAULT_MIN_ACCOUNT_GAP_MS;
  const initialDelayMs = deps.initialDelayMs ?? DEFAULT_INITIAL_DELAY_MS;
  const wakeDelayMinMs = deps.wakeDelayMinMs ?? DEFAULT_WAKE_DELAY_MIN_MS;
  const wakeDelayMaxMs = Math.max(wakeDelayMinMs, deps.wakeDelayMaxMs ?? DEFAULT_WAKE_DELAY_MAX_MS);
  const resetGraceMinMs = deps.resetGraceMinMs ?? DEFAULT_RESET_GRACE_MIN_MS;
  const resetGraceMaxMs = Math.max(resetGraceMinMs, deps.resetGraceMaxMs ?? DEFAULT_RESET_GRACE_MAX_MS);
  const staggerMinMs = deps.staggerMinMs ?? DEFAULT_STAGGER_MIN_MS;
  const staggerMaxMs = Math.max(staggerMinMs, deps.staggerMaxMs ?? DEFAULT_STAGGER_MAX_MS);
  const rateLimitBackoffMs = deps.rateLimitBackoffMs ?? DEFAULT_RATE_LIMIT_BACKOFF_MS;

  let enabled = false;
  let stopped = false;
  let inFlight = false;
  let generation = 0;
  let nextTimer = null;
  let wakeTimer = null;
  let globalBackoffUntil = 0;
  let earliestStart = 0;
  let syncRevision = 0;
  let failures = 0;
  let retryAt = null;
  let lastSyncAt = null;
  let lastRunAt = null;

  function recordAttempt(result) {
    lastRunAt = now();
    earliestStart = lastRunAt + minAccountGapMs;
    if (result?.httpStatus === 429) {
      globalBackoffUntil = backoffDeadline(result, lastRunAt, rateLimitBackoffMs);
    }
  }

  const nextRunByAccount = new Map();

  const jitter = (min, max) => Math.round(min + random() * Math.max(0, max - min));
  const gapExtraJitter = () => jitter(0, Math.min(minAccountGapMs, 60 * 1000));

  function clearTimers() {
    if (nextTimer) { clearTimer(nextTimer); nextTimer = null; }
    if (wakeTimer) { clearTimer(wakeTimer); wakeTimer = null; }
  }

  function otherDueTimes(excludeId) {
    const times = [];
    for (const [id, entry] of nextRunByAccount.entries()) {
      if (id !== excludeId) times.push(entry.dueAt);
    }
    return times;
  }

  function eligibleAccountsFrom(list) {
    const accounts = Array.isArray(list?.accounts) ? list.accounts : [];
    const activeId = list?.activeAccountId ?? null;
    const canActive = deps.canRefreshActive?.() === true;
    return {
      activeId,
      eligible: accounts.filter((account) => {
        if (!account || account.needsReauth) return false;
        if (account.id === activeId && !canActive) return false;
        return true;
      }),
    };
  }

  function scheduleInitialSlot(account, currentNow) {
    const retryAt = Number(account.onlineQuotaStatus?.retryAt);
    const minFloor = Math.max(currentNow + initialDelayMs, Number.isFinite(retryAt) ? retryAt : 0);
    const snapshot = account.quotaSnapshot;
    const checkedAt = snapshot ? Date.parse(snapshot.checkedAt) : NaN;

    let reason = "staggered";
    let candidate;
    if (!snapshot || !Number.isFinite(checkedAt) || checkedAt > currentNow) {
      candidate = minFloor + jitter(0, Math.min(minAccountGapMs, 5 * 60 * 1000));
    } else if (hasResetPassed(snapshot, currentNow)) {
      reason = "reset-boundary";
      candidate = minFloor + jitter(0, Math.min(resetGraceMaxMs, 60 * 1000));
    } else {
      const fromChecked = checkedAt + jitter(minIntervalMs, maxIntervalMs);
      candidate = fromChecked <= minFloor
        ? minFloor + jitter(0, Math.min(minAccountGapMs, 5 * 60 * 1000))
        : fromChecked;
    }

    const upcomingReset = earliestAccountResetMs(account, currentNow);
    if (upcomingReset !== null) {
      const resetDue = Math.max(minFloor, upcomingReset + jitter(resetGraceMinMs, resetGraceMaxMs));
      if (resetDue < candidate) {
        candidate = resetDue;
        reason = "reset-boundary";
      }
    }

    return { dueAt: Math.max(minFloor, candidate), reason };
  }

  function scheduleNextSlotAfterRun(accountId, currentNow) {
    const others = otherDueTimes(accountId);
    const candidate = currentNow + jitter(minIntervalMs, maxIntervalMs);
    const dueAt = spaceApart(candidate, others, minAccountGapMs, gapExtraJitter);
    nextRunByAccount.set(accountId, { dueAt, reason: "staggered" });
  }

  function armNextTimer(currentNow) {
    if (nextTimer) { clearTimer(nextTimer); nextTimer = null; }
    if (!enabled || stopped || wakeTimer || nextRunByAccount.size === 0) return;
    let earliest = null;
    for (const entry of nextRunByAccount.values()) {
      if (earliest === null || entry.dueAt < earliest) earliest = entry.dueAt;
    }
    if (earliest === null) return;
    const targetAt = Math.max(earliest, globalBackoffUntil, earliestStart);
    const delay = Math.min(MAX_TIMEOUT_MS, Math.max(0, targetAt - currentNow));
    const myGen = generation;
    nextTimer = setTimer(() => {
      nextTimer = null;
      if (!enabled || stopped || myGen !== generation) return;
      runDueOne().catch(() => {});
    }, delay);
    nextTimer?.unref?.();
  }

  async function syncSchedule({ spreadOverdue = false, index } = {}) {
    if (nextTimer) { clearTimer(nextTimer); nextTimer = null; }
    if (!enabled || stopped) return;
    const myGen = generation;
    const revision = ++syncRevision;
    const current = () => enabled && !stopped && myGen === generation && revision === syncRevision;
    let list;
    try { list = index ?? await deps.listAccounts(); }
    catch {
      if (!current()) return;
      const delay = retryDelay(failures++);
      retryAt = now() + delay;
      nextTimer = setTimer(() => {
        if (current()) syncSchedule({ spreadOverdue }).catch(() => {});
      }, delay);
      nextTimer?.unref?.();
      return;
    }
    if (!current()) return;
    failures = 0;
    retryAt = null;
    const currentNow = now();
    lastSyncAt = currentNow;
    const { eligible } = eligibleAccountsFrom(list);
    const eligibleIds = new Set(eligible.map((a) => a.id));
    for (const id of [...nextRunByAccount.keys()]) {
      if (!eligibleIds.has(id)) nextRunByAccount.delete(id);
    }

    for (const account of eligible) {
      const retryAt = Number(account.onlineQuotaStatus?.retryAt);
      const entry = nextRunByAccount.get(account.id);
      if (!entry) {
        nextRunByAccount.set(account.id, scheduleInitialSlot(account, currentNow));
        continue;
      }
      if (spreadOverdue && entry.dueAt <= currentNow) {
        entry.dueAt = currentNow + jitter(0, 30 * 1000);
        entry.reason = "wake";
      }
      if (Number.isFinite(retryAt)) entry.dueAt = Math.max(entry.dueAt, retryAt);

      const upcomingReset = earliestAccountResetMs(account, currentNow);
      if (upcomingReset !== null && entry.reason !== "reset-boundary") {
        const minResetFloor = Math.max(currentNow, Number.isFinite(retryAt) ? retryAt : 0);
        const resetDue = Math.max(minResetFloor, upcomingReset + jitter(resetGraceMinMs, resetGraceMaxMs));
        if (resetDue < entry.dueAt) {
          entry.dueAt = resetDue;
          entry.reason = "reset-boundary";
        }
      }
    }

    // Sort proposed times once, then stagger collisions and overdue checks.
    let floor = Math.max(currentNow, globalBackoffUntil, earliestStart);
    for (const entry of [...nextRunByAccount.values()].sort((a, b) => a.dueAt - b.dueAt)) {
      if (entry.dueAt < floor) entry.dueAt = floor + gapExtraJitter();
      floor = entry.dueAt + minAccountGapMs;
    }
    armNextTimer(currentNow);
  }

  async function runDueOne() {
    if (!enabled || stopped || inFlight) return { ran: false, refreshed: 0 };
    const currentNow = now();
    if (wakeTimer || currentNow < Math.max(globalBackoffUntil, earliestStart)) {
      armNextTimer(currentNow);
      return { ran: false, refreshed: 0, backoff: true };
    }
    if (deps.isBusy?.()) {
      const retryDelay = Math.min(minAccountGapMs || 60000, 60000);
      const myGen = generation;
      nextTimer = setTimer(() => {
        nextTimer = null;
        if (!enabled || stopped || myGen !== generation) return;
        runDueOne().catch(() => {});
      }, retryDelay);
      nextTimer?.unref?.();
      return { ran: false, refreshed: 0, busy: true };
    }

    const myGen = generation;
    inFlight = true;
    try {
      const list = await deps.listAccounts();
      if (!enabled || stopped || myGen !== generation) return { ran: false, refreshed: 0 };
      const { activeId, eligible } = eligibleAccountsFrom(list);
      const byId = new Map(eligible.map((a) => [a.id, a]));

      let dueAccount = null;
      let dueEntry = null;
      const nowTick = now();
      for (const [id, entry] of nextRunByAccount.entries()) {
        const account = byId.get(id);
        if (!account) continue;
        if (entry.dueAt <= nowTick && (!dueEntry || entry.dueAt < dueEntry.dueAt)) {
          dueAccount = account;
          dueEntry = entry;
        }
      }
      if (!dueAccount || !dueEntry) return { ran: false, refreshed: 0 };

      const retryAt = Number(dueAccount.onlineQuotaStatus?.retryAt);
      if (Number.isFinite(retryAt) && retryAt > nowTick) {
        nextRunByAccount.set(dueAccount.id, {
          dueAt: spaceApart(retryAt, otherDueTimes(dueAccount.id), minAccountGapMs, gapExtraJitter),
          reason: dueEntry.reason,
        });
        return { ran: false, refreshed: 0 };
      }

      const isActive = dueAccount.id === activeId;
      let refreshed = 0;
      try {
        const result = isActive
          ? await deps.refreshActiveAccount(dueAccount.id, { reason: dueEntry.reason })
          : await deps.refreshBackupAccount(dueAccount.id, { reason: dueEntry.reason });
        if (result?.refreshed) refreshed = 1;
        recordAttempt(result);
      } catch {
        recordAttempt(null);
      }
      if (enabled && !stopped && myGen === generation) {
        scheduleNextSlotAfterRun(dueAccount.id, now());
      }
      return { ran: true, checked: 1, refreshed, accountId: dueAccount.id, reason: dueEntry.reason };
    } finally {
      inFlight = false;
      if (enabled && !stopped && myGen === generation) {
        syncSchedule().catch(() => {});
      }
    }
  }

  async function runPass({ maxAgeMs = DEFAULT_STALE_AGE_MS, reason = "on-demand" } = {}) {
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
      const { activeId, eligible } = eligibleAccountsFrom(list);
      const targets = eligible.filter((account) => accountNeedsQuotaRefresh(account, now(), maxAgeMs));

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
          recordAttempt(result);
          if (result?.httpStatus === 429) break;
          if (myGen !== generation) break;
          scheduleNextSlotAfterRun(account.id, now());
        } catch {
          // Best-effort background refresh; never interrupt normal usage.
        }
      }
      return { ran: true, checked, refreshed };
    } finally {
      inFlight = false;
      if (enabled && !stopped && myGen === generation) {
        syncSchedule().catch(() => {});
      }
    }
  }

  function configure(nextEnabled) {
    const flag = nextEnabled === true;
    if (flag === enabled && !stopped) {
      if (flag) syncSchedule().catch(() => {});
      return;
    }
    enabled = flag;
    generation++;
    clearTimers();
    nextRunByAccount.clear();
    if (!enabled || stopped) return;
    syncSchedule().catch(() => {});
  }

  function onWake() {
    if (!enabled || stopped) return;
    clearTimers();
    const delay = jitter(wakeDelayMinMs, wakeDelayMaxMs);
    const myGen = generation;
    wakeTimer = setTimer(() => {
      wakeTimer = null;
      if (!enabled || stopped || myGen !== generation) return;
      syncSchedule({ spreadOverdue: true }).catch(() => {});
    }, delay);
    wakeTimer?.unref?.();
  }

  function stop() {
    stopped = true;
    enabled = false;
    generation++;
    clearTimers();
    nextRunByAccount.clear();
  }

  function getSchedule() {
    return [...nextRunByAccount.entries()]
      .map(([accountId, entry]) => ({ accountId, dueAt: entry.dueAt, reason: entry.reason }))
      .sort((a, b) => a.dueAt - b.dueAt);
  }

  return {
    configure,
    runNow: (options = {}) => runPass({ maxAgeMs: options.maxAgeMs ?? DEFAULT_STALE_AGE_MS, reason: options.reason ?? "on-demand" }),
    runDueOne,
    onWake,
    nextCheck: id => nextRunByAccount.get(id)?.dueAt ?? null,
    accountsChanged: index => syncSchedule({ index }),
    getStatus: () => ({ enabled, lastSyncAt, lastRunAt, retryAt, globalBackoffUntil }),
    scheduleNextReset: () => syncSchedule(),
    getSchedule,
    stop,
    isEnabled: () => enabled,
  };
}

module.exports = {
  createAutoQuotaRefresher,
  accountNeedsQuotaRefresh,
  hasResetPassed,
  earliestUpcomingResetMs,
  earliestAccountResetMs,
  spaceApart,
  DEFAULT_MIN_INTERVAL_MS,
  DEFAULT_MAX_INTERVAL_MS,
  DEFAULT_POLL_INTERVAL_MS,
  DEFAULT_MIN_ACCOUNT_GAP_MS,
  DEFAULT_STALE_AGE_MS,
};
