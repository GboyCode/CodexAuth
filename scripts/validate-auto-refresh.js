const assert = require("node:assert/strict");
const {
  createAutoQuotaRefresher,
  accountNeedsQuotaRefresh,
  hasResetPassed,
  earliestUpcomingResetMs,
  spaceApart,
  DEFAULT_MIN_INTERVAL_MS,
  DEFAULT_MAX_INTERVAL_MS,
  DEFAULT_MIN_ACCOUNT_GAP_MS,
} = require("../src/quota/auto-refresh");

(async () => {
  const now = 1_800_000_000_000;
  const iso = (ms) => new Date(ms).toISOString();
  const tick = () => new Promise((resolve) => setImmediate(resolve));

  assert.equal(DEFAULT_MIN_INTERVAL_MS, 60 * 60 * 1000, "default minimum interval is 1 hour");
  assert.equal(DEFAULT_MAX_INTERVAL_MS, 120 * 60 * 1000, "default maximum interval is 2 hours");
  assert.equal(DEFAULT_MIN_ACCOUNT_GAP_MS, 5 * 60 * 1000, "default minimum gap between accounts is 5 minutes");

  const bulk = { accounts: Array.from({ length: 1000 }, (_, i) => ({ id: String(i) })) };
  let randomCalls = 0;
  const large = createAutoQuotaRefresher({
    listAccounts: async () => bulk, now: () => now, random: () => { randomCalls++; return 0.5; },
    setTimeout: () => null,
  });
  large.configure(true);
  await tick();
  const slots = large.getSchedule();
  assert.equal(slots.length, 1000);
  assert.ok(randomCalls <= 2000, "a collision should not revisit every prior account");
  slots.forEach(({ accountId, dueAt }, i) => {
    assert.equal(large.nextCheck(accountId), dueAt);
    if (i) assert.ok(dueAt >= slots[i - 1].dueAt + DEFAULT_MIN_ACCOUNT_GAP_MS);
  });
  large.stop();

  // 1. Reset boundary detection
  assert.equal(hasResetPassed({ checkedAt: iso(now - 60000), session: { resetsAt: (now - 1000) / 1000, usedPercent: 100 } }, now), true);
  assert.equal(hasResetPassed({ checkedAt: iso(now - 500), session: { resetsAt: (now - 1000) / 1000, usedPercent: 0 } }, now), false);
  assert.equal(hasResetPassed({ checkedAt: iso(now - 60000), session: { resetsAt: (now + 60000) / 1000, usedPercent: 100 } }, now), false);

  // 2. Account eligibility rules
  assert.equal(accountNeedsQuotaRefresh({ id: "reauth", needsReauth: true }, now, 60000), false);
  assert.equal(accountNeedsQuotaRefresh({ id: "backoff", onlineQuotaStatus: { retryAt: now + 5000 } }, now, 60000), false);
  assert.equal(accountNeedsQuotaRefresh({ id: "missing" }, now, 60000), true);
  assert.equal(accountNeedsQuotaRefresh({ id: "fresh", quotaSnapshot: { checkedAt: iso(now - 5000), session: { resetsAt: (now + 3600000) / 1000, usedPercent: 20 } } }, now, 60000), false);
  assert.equal(accountNeedsQuotaRefresh({ id: "stale", quotaSnapshot: { checkedAt: iso(now - 120000), session: { resetsAt: (now + 3600000) / 1000, usedPercent: 20 } } }, now, 60000), true);
  assert.equal(accountNeedsQuotaRefresh({ id: "just-reset", quotaSnapshot: { checkedAt: iso(now - 10000), session: { resetsAt: (now - 1000) / 1000, usedPercent: 100 } } }, now, 60000), true);

  // 3. Earliest upcoming reset skips 0% unused accounts
  const earliest = earliestUpcomingResetMs([
    { id: "unused", quotaSnapshot: { session: { resetsAt: (now + 10000) / 1000, usedPercent: 0 } } },
    { id: "used-later", quotaSnapshot: { session: { resetsAt: (now + 90000) / 1000, usedPercent: 40 } } },
    { id: "used-sooner", quotaSnapshot: { session: { resetsAt: (now + 30000) / 1000, usedPercent: 100 } } },
  ], now);
  assert.equal(earliest, now + 30000);

  // 4. Minimum spacing helper guarantees separation from all existing timestamps
  const spaced = spaceApart(1000, [1000, 1200, 1600], 500, () => 25);
  assert.ok(spaced >= 2100, "pushes colliding timestamp past the entire cluster");

  // 5. Per-account randomized 1-2h staggered scheduling, single-account execution, reset pull-in, and wake re-spread
  let clock = now;
  let timerSeq = 0;
  const scheduledTimers = new Map();
  const fakeSetTimeout = (fn, delay) => {
    const id = ++timerSeq;
    scheduledTimers.set(id, { id, fn, delay, fireAt: clock + delay });
    return { id, unref() {} };
  };
  const fakeClearTimeout = (handle) => { if (handle) scheduledTimers.delete(handle.id); };

  const randomSeq = [0.1, 0.7, 0.35, 0.9, 0.25, 0.6, 0.8, 0.15, 0.45, 0.55];
  let randIdx = 0;
  const fakeRandom = () => randomSeq[randIdx++ % randomSeq.length];

  const bgCalls = [];
  const bgAccounts = [
    { id: "a1", quotaSnapshot: { checkedAt: iso(now - 10 * 60000), session: { resetsAt: (now + 4 * 3600000) / 1000, usedPercent: 30 } } },
    { id: "a2", quotaSnapshot: { checkedAt: iso(now - 10 * 60000), session: { resetsAt: (now + 4 * 3600000) / 1000, usedPercent: 50 } } },
    { id: "a3", quotaSnapshot: { checkedAt: iso(now - 10 * 60000), session: { resetsAt: (now + 20 * 60000) / 1000, usedPercent: 100 } } },
    { id: "a4", needsReauth: true },
  ];

  const staggered = createAutoQuotaRefresher({
    now: () => clock,
    random: fakeRandom,
    setTimeout: fakeSetTimeout,
    clearTimeout: fakeClearTimeout,
    listAccounts: async () => ({ activeAccountId: "a1", accounts: bgAccounts }),
    canRefreshActive: () => true,
    refreshActiveAccount: async (id, meta) => {
      bgCalls.push({ kind: "active", id, reason: meta.reason, at: clock });
      bgAccounts[0].quotaSnapshot.checkedAt = iso(clock);
      return { refreshed: true };
    },
    refreshBackupAccount: async (id, meta) => {
      bgCalls.push({ kind: "backup", id, reason: meta.reason, at: clock });
      const target = bgAccounts.find((a) => a.id === id);
      if (target) {
        target.quotaSnapshot.checkedAt = iso(clock);
        if (id === "a3") {
          target.quotaSnapshot.session.resetsAt = (clock + 5 * 3600000) / 1000;
          target.quotaSnapshot.session.usedPercent = 0;
        }
      }
      return { refreshed: true };
    },
  });

  staggered.configure(true);
  await tick();
  assert.equal(bgCalls.length, 0, "configure(true) must not fire synchronous network calls");

  const initialSchedule = staggered.getSchedule();
  assert.equal(initialSchedule.length, 3, "skips needsReauth accounts from scheduling");
  assert.equal(initialSchedule[0].accountId, "a3", "account with upcoming reset is pulled in earliest");
  assert.equal(initialSchedule[0].reason, "reset-boundary");
  assert.ok(initialSchedule[0].dueAt >= now + 20 * 60000 + 30000 && initialSchedule[0].dueAt <= now + 20 * 60000 + 90000);
  for (let i = 1; i < initialSchedule.length; i++) {
    assert.ok(initialSchedule[i].dueAt - initialSchedule[i - 1].dueAt >= DEFAULT_MIN_ACCOUNT_GAP_MS,
      "all accounts are spaced by at least minAccountGapMs");
  }
  for (const item of initialSchedule.slice(1)) {
    const intervalFromCheck = item.dueAt - (now - 10 * 60000);
    assert.ok(intervalFromCheck >= DEFAULT_MIN_INTERVAL_MS && intervalFromCheck <= DEFAULT_MAX_INTERVAL_MS + DEFAULT_MIN_ACCOUNT_GAP_MS * 3,
      "regular accounts are scheduled on a 1-2h cadence");
  }

  // Advance clock to earliest timer (a3 reset-boundary) and fire ONLY that single timer
  const firstTimer = [...scheduledTimers.values()][0];
  clock = firstTimer.fireAt;
  scheduledTimers.delete(firstTimer.id);
  firstTimer.fn();
  await tick();
  await tick();

  assert.equal(bgCalls.length, 1, "each timer tick refreshes ONLY one due account");
  assert.deepEqual(bgCalls[0], { kind: "backup", id: "a3", reason: "reset-boundary", at: clock });

  const afterFirstRun = staggered.getSchedule();
  const a3Next = afterFirstRun.find((entry) => entry.accountId === "a3");
  assert.equal(a3Next.reason, "staggered", "refreshed account transitions to 1-2h random cadence");
  assert.ok(a3Next.dueAt >= clock + DEFAULT_MIN_INTERVAL_MS, "rescheduled at least 1 hour out");
  assert.ok(a3Next.dueAt <= clock + DEFAULT_MAX_INTERVAL_MS + DEFAULT_MIN_ACCOUNT_GAP_MS * 3, "rescheduled within 2h (+ spacing)");
  for (let i = 1; i < afterFirstRun.length; i++) {
    assert.ok(afterFirstRun[i].dueAt - afterFirstRun[i - 1].dueAt >= DEFAULT_MIN_ACCOUNT_GAP_MS,
      "spacing invariant holds after rescheduling");
  }

  // Simulate Mac sleeping for 4 hours so all 3 accounts become overdue; onWake must re-spread them instead of bursting
  clock += 4 * 3600000;
  staggered.onWake();
  const wakeTimer = [...scheduledTimers.values()].find((t) => t.delay >= 30000 && t.delay <= 90000);
  assert.ok(wakeTimer, "onWake waits randomized 30-90s before syncing");
  clock = wakeTimer.fireAt;
  scheduledTimers.delete(wakeTimer.id);
  wakeTimer.fn();
  await tick();
  await tick();
  assert.equal(bgCalls.length, 1, "onWake does not fire an immediate burst of requests");
  const afterWake = staggered.getSchedule();
  assert.equal(afterWake.length, 3);
  for (let i = 1; i < afterWake.length; i++) {
    assert.ok(afterWake[i].dueAt - afterWake[i - 1].dueAt >= DEFAULT_MIN_ACCOUNT_GAP_MS,
      "overdue accounts after sleep are re-spread at least 5 minutes apart");
  }
  staggered.stop();

  // 6. Explicit Usage-page runNow: staggered execution + macOS active support + 429 global backoff + slot advancement
  clock = now;
  const calls = [];
  const sleeps = [];
  const accounts = [
    { id: "active", quotaSnapshot: { checkedAt: iso(now - 40 * 60000), session: { resetsAt: (now + 4 * 3600000) / 1000, usedPercent: 80 } } },
    { id: "b1", quotaSnapshot: { checkedAt: iso(now - 40 * 60000), session: { resetsAt: (now + 4 * 3600000) / 1000, usedPercent: 50 } } },
    { id: "b2", quotaSnapshot: { checkedAt: iso(now - 40 * 60000), session: { resetsAt: (now + 4 * 3600000) / 1000, usedPercent: 100 } } },
    { id: "b3", quotaSnapshot: { checkedAt: iso(now - 40 * 60000), session: { resetsAt: (now + 4 * 3600000) / 1000, usedPercent: 100 } } },
  ];
  const refresher = createAutoQuotaRefresher({
    now: () => clock,
    random: () => 0.5,
    sleep: async (ms) => { sleeps.push(ms); },
    initialDelayMs: 60000,
    staggerMinMs: 3000,
    staggerMaxMs: 7000,
    rateLimitBackoffMs: 1800000,
    listAccounts: async () => ({ activeAccountId: "active", accounts }),
    canRefreshActive: () => true,
    refreshActiveAccount: async (id) => { calls.push(["active", id]); return { refreshed: true }; },
    refreshBackupAccount: async (id) => {
      calls.push(["backup", id]);
      if (id === "b2") return { refreshed: false, httpStatus: 429 };
      return { refreshed: true };
    },
  });

  refresher.configure(true);
  await tick();
  assert.equal(calls.length, 0, "configure(true) must not fire synchronous network calls at startup");

  const pass = await refresher.runNow({ maxAgeMs: 15 * 60000 });
  assert.deepEqual(calls, [["active", "active"], ["backup", "b1"], ["backup", "b2"]], "stops pass immediately on HTTP 429");
  assert.deepEqual(sleeps, [5000, 5000], "staggers requests between accounts");
  assert.equal(pass.refreshed, 2);

  // Refreshed accounts had their next background slots pushed out 1-2h
  const postRunNow = refresher.getSchedule();
  const activeSlot = postRunNow.find((entry) => entry.accountId === "active");
  assert.ok(activeSlot.dueAt >= clock + DEFAULT_MIN_INTERVAL_MS, "runNow pushes refreshed accounts into next 1-2h window");

  // Global backoff prevents immediate retry after 429
  const blocked = await refresher.runNow({ maxAgeMs: 15 * 60000 });
  assert.equal(blocked.backoff, true);
  assert.equal(calls.length, 3);

  // Disabling prevents any run
  clock += 2000000;
  refresher.configure(false);
  const disabled = await refresher.runNow({ maxAgeMs: 15 * 60000 });
  assert.equal(disabled.ran, false);
  refresher.stop();

  scheduledTimers.clear();
  let unavailable = false;
  const list = { accounts: [] };
  const attempts = [];
  const scheduler = createAutoQuotaRefresher({
    now: () => clock, random: () => 0, setTimeout: fakeSetTimeout, clearTimeout: fakeClearTimeout,
    listAccounts: async () => { if (unavailable) throw Error("temporary"); return list; },
    refreshBackupAccount: async () => {
      attempts.push(clock);
      return attempts.length === 1 ? { httpStatus: 429, retryAt: clock + 3600000 } : { refreshed: true };
    },
  });
  const advance = async () => {
    assert.equal(scheduledTimers.size, 1);
    const timer = [...scheduledTimers.values()][0];
    clock = timer.fireAt;
    scheduledTimers.delete(timer.id);
    timer.fn();
    await tick();
  };
  scheduler.configure(true);
  await tick();
  assert.equal(scheduledTimers.size, 0);
  list.accounts = ["a", "b", "c"].map(id => ({ id }));
  await scheduler.accountsChanged(list);
  assert.equal(scheduledTimers.size, 1);
  unavailable = true;
  await scheduler.scheduleNextReset();
  assert.equal(scheduler.getStatus().retryAt, clock + 5000);
  unavailable = false;
  await advance();
  assert.equal(scheduler.getStatus().retryAt, null);
  await advance();
  await advance();
  await advance();
  assert.equal(attempts.length, 3);
  assert.ok(attempts[1] - attempts[0] >= 3600000);
  assert.ok(attempts[2] - attempts[1] >= DEFAULT_MIN_ACCOUNT_GAP_MS);
  scheduler.stop();
  assert.equal(scheduledTimers.size, 0);

  console.log("Auto quota refresh validation passed: 1-2h per-account randomized staggering, minimum spacing, single-account ticks, reset pull-in, wake re-spread, 429 backoff and deferred startup.");
})().catch((error) => { console.error(error); process.exitCode = 1; });
