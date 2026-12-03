const assert = require("node:assert/strict");
const {
  createAutoQuotaRefresher,
  accountNeedsQuotaRefresh,
  hasResetPassed,
  earliestUpcomingResetMs,
} = require("../src/quota/auto-refresh");

(async () => {
  const now = 1_800_000_000_000;
  const iso = (ms) => new Date(ms).toISOString();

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

  // 4. Staggered execution + macOS active support + 429 global backoff
  let clock = now;
  const calls = [];
  const sleeps = [];
  const accounts = [
    { id: "active", quotaSnapshot: { checkedAt: iso(now - 40 * 60000), session: { resetsAt: (now + 3600000) / 1000, usedPercent: 80 } } },
    { id: "b1", quotaSnapshot: { checkedAt: iso(now - 40 * 60000), session: { resetsAt: (now + 3600000) / 1000, usedPercent: 50 } } },
    { id: "b2", quotaSnapshot: { checkedAt: iso(now - 40 * 60000), session: { resetsAt: (now + 3600000) / 1000, usedPercent: 100 } } },
    { id: "b3", quotaSnapshot: { checkedAt: iso(now - 40 * 60000), session: { resetsAt: (now + 3600000) / 1000, usedPercent: 100 } } },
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
  assert.equal(calls.length, 0, "configure(true) must not fire synchronous network calls at startup");

  const pass = await refresher.runNow({ maxAgeMs: 15 * 60000 });
  assert.deepEqual(calls, [["active", "active"], ["backup", "b1"], ["backup", "b2"]], "stops pass immediately on HTTP 429");
  assert.deepEqual(sleeps, [5000, 5000], "staggers requests between accounts");
  assert.equal(pass.refreshed, 2);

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

  console.log("Auto quota refresh validation passed: reset boundaries, eligibility, staggering, active macOS support, 429 backoff and deferred startup.");
})().catch((error) => { console.error(error); process.exitCode = 1; });
