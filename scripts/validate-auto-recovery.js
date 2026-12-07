const assert = require("node:assert/strict");
const net = require("node:net");
const os = require("node:os");
const path = require("node:path");
const { EventEmitter } = require("node:events");
const { createAutoRecovery, rankAccounts, isQuotaFailure, isAuthRevocationFailure, recoveryJob, canRestart, quotaExclusion, isAccountExcluded, AUTH_REVOKED_CONTINUE_PROMPT } = require("../src/auto-recovery");
const { createRecoveryCountdown, COUNTDOWN_MS } = require("../src/recovery-countdown");
const { createDesktopBridge, pipeRequest, parseToolResult } = require("../src/codex-desktop-bridge");

const NOW = 1800000000000;
const clone = (value) => JSON.parse(JSON.stringify(value));
const account = (id, used = 20, reset = 7200) => ({ id, identity: { userId: `workspace-${id}` },
  quotaSnapshot: { schemaVersion: 2, source: "local", checkedAt: new Date(NOW - 1000).toISOString(),
    session: { usedPercent: used, resetsAt: NOW / 1000 + reset }, weekly: { usedPercent: used, resetsAt: NOW / 1000 + 86400 } } });
const businessWithoutQuota = (id) => ({ ...account(id), identity: { userId: `workspace-${id}`, planType: "team" }, quotaSnapshot: null });
const failed = (id = "task", turnId = "failed-turn") => ({ thread: { id, kind: "codex", hostId: "local", status: { type: "systemError" } },
  turns: [{ id: turnId, status: "failed", completedAt: NOW / 1000, error: { codexErrorInfo: "usageLimitExceeded" } }] });

function fixture(options = {}) {
  let clock = NOW, stored = options.journal ?? null, activeId = "a", switches = 0, sends = 0, reads = 0, warnings = 0;
  const opened = [];
  const results = new Map([["task", failed()]]);
  const accounts = [account("a", 100), account("b"), account("c", 30)];
  const bridge = {
    listThreads: async () => ({ pinnedThreads: [], threads: [...results].map(([id, value]) => ({ id, kind: "codex", hostId: "local", updatedAt: clock / 1000, status: value.thread.status.type })), ...options.list }),
    readThread: async (id) => { reads++; return clone(results.get(id)); },
    readUsage: async () => ({ ordinaryUsageAllowed: true, accountId: `workspace-${activeId}`, ...options.usage }),
    continueThread: async (id) => {
      sends++;
      if (options.sendError) throw new Error("connection closed after sending");
      results.set(id, { ...results.get(id), thread: { ...results.get(id).thread, status: { type: "active" } }, turns: [{ id: "new-turn", status: "inProgress" }] });
    },
    openThread: async (id) => {
      assert.equal(stored.pending.navigationAttempted, true, "persist navigation attempt before opening a page");
      opened.push(id);
      if (options.navigationError) throw new Error("navigation unavailable");
    },
    reset() {},
  };
  let recovery;
  const deps = {
    checkCandidate: async (id, allowed, force) => options.checkCandidate ? options.checkCandidate(id, allowed, force) : { available: true },
    runAccountOperation: (task) => task(),
    now: () => clock, bridge, getAnchor: async () => "task",
    getAccounts: async () => ({ activeAccountId: activeId, accounts }),
    loadJournal: async () => clone(stored), saveJournal: async (value) => { stored = clone(value); },
    beforeSwitch: async (...args) => { warnings++; return options.beforeSwitch ? options.beforeSwitch(...args) : "elapsed"; },
    switchAccount: async (id, source, allowed) => {
      assert.equal(source, activeId); assert.equal(allowed(), true); switches++; activeId = id;
      if (options.disableDuringSwitch) recovery.configure(false, null);
    },
  };
  recovery = createAutoRecovery(deps);
  recovery.configure(true, NOW - 1000);
  return { recovery, deps, bridge, accounts, results, setActive: (id) => { activeId = id; }, advance: (ms) => { clock += ms; },
    stats: () => ({ switches, sends, reads, warnings, stored, activeId, opened }) };
}

function countdownFixture(getSeconds) {
  let clock = NOW, timer = null, win;
  const states = [];
  const countdown = createRecoveryCountdown({ getSeconds, now: () => clock,
    schedule: (fn) => { timer = fn; return 1; }, unschedule: () => { timer = null; },
    createWindow: () => {
      win = new EventEmitter(); win.webContents = new EventEmitter(); win.shown = false; win.destroyed = false;
      win.webContents.send = (_channel, value) => states.push(value);
      win.show = () => { win.shown = true; }; win.focus = () => {};
      win.isDestroyed = () => win.destroyed;
      win.destroy = () => { win.destroyed = true; win.emit("closed"); };
      return win;
    },
  });
  return { countdown, states, window: () => win, jump: (ms) => { clock += ms; timer?.(); },
    advance: (ms) => { for (let i = 0; i < ms; i += 250) { clock += Math.min(250, ms - i); timer?.(); } } };
}

async function run() {
  function resetFixture(options = {}) {
    let resets = 0;
    const f = fixture({ ...options, checkCandidate: async (id) => {
      const quota = f.accounts.find((item) => item.id === id).quotaSnapshot;
      return { available: quota.weekly.usedPercent < 98, quota };
    } });
    for (const item of f.accounts) {
      item.identity.planType = item.id === "b" ? "team" : "plus";
      item.quotaSnapshot = { ...item.quotaSnapshot, planType: item.identity.planType, accountId: item.identity.userId,
        session: null, weekly: { usedPercent: 100, windowMinutes: 10080, resetsAt: NOW / 1000 + 86400 },
        resetCredits: { availableCount: item.id === "c" ? 0 : 1 } };
    }
    f.deps.resetEnabled = () => true;
    const expiryById = {};
    f.deps.readResetCandidate = async (id, allowed) => ({ ...await f.deps.checkCandidate(id, allowed),
      resetCredit: { id: `credit-${id}`, expiresAt: Object.hasOwn(expiryById, id) ? expiryById[id] : NOW + 86400000 } });
    f.deps.resetCandidate = async (id, source, allowed, beforeConsume, expectedCredit) => {
      assert.equal(id, options.target ?? "b"); assert.equal(source, "a"); assert.equal(allowed(), true);
      assert.equal(expectedCredit.id, `credit-${id}`, "redeem the card selected before the countdown");
      if (!await beforeConsume()) return { available: null };
      resets++;
      if (options.resetFails) {
        f.accounts.find(item => item.id === id).autoResetAttempt = { status: "pending" };
        return { available: null, reason: "fake unconfirmed redemption" };
      }
      f.accounts.find(item => item.id === id).quotaSnapshot.weekly.usedPercent = 0;
      return { available: true };
    };
    return { ...f, expiryById, resets: () => resets };
  }
  let warningLabel;
  const resetSuccess = resetFixture({ beforeSwitch: async (details) => { warningLabel = details.targetLabel; return "elapsed"; } });
  await resetSuccess.recovery.tick();
  assert.equal(resetSuccess.resets(), 1);
  assert.equal(resetSuccess.stats().activeId, "b");
  assert.match(warningLabel, /1 张重置卡/);
  const plusFirst = resetFixture({ target: "c" });
  plusFirst.accounts[2].quotaSnapshot.resetCredits.availableCount = 1;
  plusFirst.accounts[1].quotaSnapshot.session = { usedPercent: 100, windowMinutes: 300, resetsAt: NOW / 1000 + 7200 };
  plusFirst.expiryById.c = NOW + 30 * 86400000; plusFirst.expiryById.b = NOW + 2 * 86400000;
  await plusFirst.recovery.tick(); assert.equal(plusFirst.stats().activeId, "c", "exhausted Plus resets precede 5h Business resets");
  const fiveHourFirst = resetFixture({ target: "d" });
  const fiveHourTeam = clone(fiveHourFirst.accounts[1]);
  fiveHourTeam.id = "d"; fiveHourTeam.identity.userId = "workspace-d"; fiveHourTeam.quotaSnapshot.accountId = "workspace-d";
  fiveHourTeam.quotaSnapshot.session = { usedPercent: 10, windowMinutes: 300, resetsAt: NOW / 1000 + 7200 };
  fiveHourFirst.accounts.push(fiveHourTeam);
  await fiveHourFirst.recovery.tick(); assert.equal(fiveHourFirst.stats().activeId, "d", "5h Business precedes weekly-only Business despite its later ID");
  const duplicateTeam = (f, id) => {
    const candidate = clone(f.accounts[1]);
    candidate.id = id; candidate.identity.userId = `workspace-${id}`; candidate.quotaSnapshot.accountId = `workspace-${id}`;
    f.accounts.push(candidate);
  };
  const soonerCard = resetFixture({ target: "d" }); duplicateTeam(soonerCard, "d");
  soonerCard.expiryById.b = NOW + 30 * 86400000; soonerCard.expiryById.d = NOW + 2 * 86400000;
  await soonerCard.recovery.tick(); assert.equal(soonerCard.stats().activeId, "d", "choose two-day expiry before month-end across same-plan accounts");
  const unknownExpiry = resetFixture({ target: "d" }); duplicateTeam(unknownExpiry, "d");
  unknownExpiry.expiryById.b = null; unknownExpiry.expiryById.d = NOW + 2 * 86400000;
  await unknownExpiry.recovery.tick(); assert.equal(unknownExpiry.stats().activeId, "d", "known nearer expiry takes precedence over null expiry");
  const invalidExpiry = resetFixture({ target: "d" }); duplicateTeam(invalidExpiry, "d");
  invalidExpiry.expiryById.b = NOW - 1;
  await invalidExpiry.recovery.tick(); assert.equal(invalidExpiry.stats().activeId, "d", "expired candidate never triggers redemption");
  const expiryLookupFails = resetFixture({ target: "d" }); duplicateTeam(expiryLookupFails, "d");
  const readCards = expiryLookupFails.deps.readResetCandidate;
  expiryLookupFails.deps.readResetCandidate = (id, allowed) => id === "b" ? { available: null } : readCards(id, allowed);
  await expiryLookupFails.recovery.tick(); assert.equal(expiryLookupFails.stats().activeId, "d", "failed card lookup cannot win sorting using old data");
  const availableDuringCardRead = resetFixture({ target: "d" }); duplicateTeam(availableDuringCardRead, "d");
  const readRecoveredCards = availableDuringCardRead.deps.readResetCandidate;
  availableDuringCardRead.deps.readResetCandidate = (id, allowed) => {
    if (id === "d") availableDuringCardRead.accounts.find(item => item.id === id).quotaSnapshot.weekly.usedPercent = 0;
    return readRecoveredCards(id, allowed);
  };
  await availableDuringCardRead.recovery.tick();
  assert.equal(availableDuringCardRead.stats().activeId, "d"); assert.equal(availableDuringCardRead.resets(), 0, "newly available ordinary quota avoids spending any card");
  const keepWeekly = resetFixture();
  keepWeekly.accounts[2].quotaSnapshot.resetCredits.availableCount = 1;
  keepWeekly.accounts[2].quotaSnapshot.session = { usedPercent: 100, windowMinutes: 300, resetsAt: NOW / 1000 + 7200 };
  keepWeekly.accounts[2].quotaSnapshot.weekly.usedPercent = 30;
  await keepWeekly.recovery.tick(); assert.equal(keepWeekly.stats().activeId, "b", "skip Plus with only 5h exhausted and preserve its weekly allowance");
  const noExhaustedWeeks = resetFixture();
  noExhaustedWeeks.accounts[1].quotaSnapshot.session = { usedPercent: 100, windowMinutes: 300, resetsAt: NOW / 1000 + 7200 };
  noExhaustedWeeks.accounts[1].quotaSnapshot.weekly.usedPercent = 25;
  await noExhaustedWeeks.recovery.tick();
  assert.equal(noExhaustedWeeks.stats().warnings, 0); assert.equal(noExhaustedWeeks.resets(), 0);
  const desktopReset = resetFixture();
  delete desktopReset.accounts[1].quotaSnapshot.accountId;
  desktopReset.accounts[1].quotaSnapshot.source = "local-desktop";
  await desktopReset.recovery.tick(); assert.equal(desktopReset.resets(), 1, "a bound desktop snapshot without accountId can nominate a live-checked standby");
  const preferOrdinary = resetFixture(); preferOrdinary.accounts[2].quotaSnapshot.weekly.usedPercent = 30;
  await preferOrdinary.recovery.tick();
  assert.equal(preferOrdinary.stats().activeId, "c"); assert.equal(preferOrdinary.resets(), 0);
  const disabledReset = resetFixture(); disabledReset.deps.resetEnabled = () => false;
  await disabledReset.recovery.tick(); assert.equal(disabledReset.resets(), 0); assert.equal(disabledReset.stats().warnings, 0);
  const cancelledReset = resetFixture({ beforeSwitch: async () => "cancelled" });
  await cancelledReset.recovery.tick(); assert.equal(cancelledReset.resets(), 0);
  const unknownReset = resetFixture(); unknownReset.deps.checkCandidate = async () => ({ available: null });
  await unknownReset.recovery.tick(); assert.equal(unknownReset.stats().warnings, 0);
  const failedReset = resetFixture({ resetFails: true });
  await failedReset.recovery.tick(); await failedReset.recovery.tick();
  assert.equal(failedReset.resets(), 1); assert.equal(failedReset.stats().switches, 0);
  assert.match(failedReset.recovery.getStatus().message, /暂停自动用卡/);
  const resumeDuringReset = resetFixture();
  const redeem = resumeDuringReset.deps.resetCandidate;
  resumeDuringReset.deps.resetCandidate = async (...args) => {
    resumeDuringReset.results.set("task", { ...failed(), thread: { ...failed().thread, status: { type: "idle" } }, turns: [{ id: "new-turn", status: "completed" }] });
    return redeem(...args);
  };
  await resumeDuringReset.recovery.tick(); assert.equal(resumeDuringReset.resets(), 0);
  const newWork = resetFixture(); const redeemIdle = newWork.deps.resetCandidate;
  newWork.deps.resetCandidate = async (...args) => {
    newWork.results.set("other", { ...failed("other"), thread: { ...failed("other").thread, status: { type: "active" } } });
    return redeemIdle(...args);
  };
  await newWork.recovery.tick(); assert.equal(newWork.resets(), 0);
  const rejectedOnline = fixture({ checkCandidate: async () => ({ available: null }) });
  await rejectedOnline.recovery.tick();
  assert.equal(rejectedOnline.stats().switches, 0);
  assert.equal(rejectedOnline.stats().warnings, 0, "unknown online quota must not trigger a countdown or restart");
  const nextOnline = fixture({ checkCandidate: async (id) => ({ available: id === "c" }) });
  await nextOnline.recovery.tick();
  assert.equal(nextOnline.stats().activeId, "c", "skip a candidate that fails the online check");
  const changedOnline = fixture({ checkCandidate: async (_id, _allowed, force) => ({ available: !force }) });
  await changedOnline.recovery.tick();
  assert.equal(changedOnline.stats().switches, 0, "recheck after countdown before closing Codex");
  assert.equal(changedOnline.stats().stored?.handled?.length ?? 0, 0, "a failed precheck leaves the task eligible for retry");
  const unavailableReader = fixture(); delete unavailableReader.deps.checkCandidate;
  await unavailableReader.recovery.tick(); assert.equal(unavailableReader.stats().switches, 0);
  const workDuringQuery = fixture({ checkCandidate: async (_id, _allowed, force) => {
    if (force) workDuringQuery.results.set("other", { ...failed("other"), thread: { ...failed("other").thread, status: { type: "active" } } });
    return { available: true };
  } });
  await workDuringQuery.recovery.tick();
  assert.equal(workDuringQuery.stats().switches, 0, "work started during HTTP must block a restart");
  const latePrecheck = fixture();
  latePrecheck.deps.switchAccount = async () => { throw Object.assign(new Error("quota changed"), { code: "ONLINE_PREFLIGHT" }); };
  await latePrecheck.recovery.tick();
  assert.equal(latePrecheck.stats().stored.pending, null);
  assert.equal(latePrecheck.stats().stored.handled.length, 0, "last-moment precheck failure remains retryable");
  const remembered = account("remembered", 97);
  const denied = { accountId: "workspace-remembered", ordinaryUsageAllowed: false,
    rateLimitsByLimitId: { codex: { primary: { usedPercent: 80, resetsAt: NOW / 1000 + 7200 },
      secondary: { usedPercent: 100, resetsAt: NOW / 1000 + 86400 } } } };
  const block = quotaExclusion(remembered, denied, NOW);
  assert.equal(block.retryAt, NOW + 86400000, "live exhausted weekly limit overrides a lagging 3% snapshot");
  assert.equal(isAccountExcluded(remembered, block, NOW + 31 * 60000), true);
  assert.equal(isAccountExcluded(remembered, block, NOW + 7200000), true, "5h reset cannot release an exhausted week");
  assert.equal(isAccountExcluded(remembered, block, NOW + 86400000), false);
  assert.equal(rankAccounts([remembered], "a", { remembered: block }, NOW + 31 * 60000).length, 0);
  const sessionOnly = clone(denied); sessionOnly.rateLimitsByLimitId.codex.primary.usedPercent = 100;
  sessionOnly.rateLimitsByLimitId.codex.secondary.usedPercent = 20;
  assert.equal(quotaExclusion(remembered, sessionOnly, NOW).retryAt, NOW + 7200000);
  sessionOnly.rateLimitsByLimitId.codex.secondary.usedPercent = 100;
  assert.equal(quotaExclusion(remembered, sessionOnly, NOW).retryAt, NOW + 86400000, "wait for both exhausted windows");
  assert.equal(quotaExclusion(remembered, { ...sessionOnly, accountId: "other" }, NOW).retryAt,
    NOW + 86400000, "mismatched live account falls back to conservative local reset times");
  const legacyExpiry = NOW + 30 * 60000;
  assert.equal(isAccountExcluded(remembered, legacyExpiry, NOW + 31 * 60000), true, "old journal entries must not silently expire after upgrading");
  const unknownBlock = quotaExclusion(businessWithoutQuota("unknown"), null, NOW);
  assert.equal(unknownBlock.retryAt, null);
  assert.equal(isAccountExcluded(businessWithoutQuota("unknown"), unknownBlock, NOW + 30 * 60000 - 1), true);
  assert.equal(isAccountExcluded(businessWithoutQuota("unknown"), unknownBlock, NOW + 30 * 60000), false,
    "missing reset data permits a live retry after cooldown, including old journals");
  const learnedReset = account("unknown", 100);
  learnedReset.quotaSnapshot.checkedAt = new Date(NOW + 60000).toISOString();
  learnedReset.quotaSnapshot.weekly.usedPercent = 20;
  assert.equal(isAccountExcluded(learnedReset, unknownBlock, NOW + 60000), true);
  assert.equal(isAccountExcluded(learnedReset, unknownBlock, NOW + 7200000), false, "new reset evidence can release a previously unknown reset");
  const restoredQuota = clone(remembered);
  restoredQuota.quotaSnapshot.checkedAt = new Date(NOW + 60000).toISOString();
  restoredQuota.quotaSnapshot.session.usedPercent = 10;
  restoredQuota.quotaSnapshot.weekly.usedPercent = 10;
  assert.equal(isAccountExcluded(restoredQuota, block, NOW + 60000), false, "new observed available quota lifts the block early");
  restoredQuota.quotaSnapshot.source = "local-desktop";
  assert.equal(isAccountExcluded(restoredQuota, block, NOW + 60000), false, "desktop observations lift known-reset exclusions");
  assert.equal(isAccountExcluded(restoredQuota, unknownBlock, NOW + 60000), false, "desktop observations lift unknown-reset exclusions immediately");
  assert.equal(rankAccounts([restoredQuota], "a", { remembered: unknownBlock }, NOW + 60000).length, 1);
  restoredQuota.quotaSnapshot.weekly.checkedAt = new Date(NOW - 1000).toISOString();
  assert.equal(isAccountExcluded(restoredQuota, block, NOW + 60000), true, "a newer envelope cannot renew an old weekly observation");
  delete restoredQuota.quotaSnapshot.weekly.checkedAt;
  const changedReset = clone(learnedReset);
  changedReset.quotaSnapshot.source = "local-desktop";
  changedReset.quotaSnapshot.session.resetsAt = NOW / 1000 + 3600;
  assert.equal(isAccountExcluded(changedReset, block, NOW + 3600000), false,
    "latest depleted-window reset replaces a later saved reset");
  changedReset.quotaSnapshot.session.resetsAt = NOW / 1000 + 2 * 86400;
  assert.equal(isAccountExcluded(changedReset, block, NOW + 86400000), true,
    "a later observed reset prevents reuse at the outdated reset time");
  restoredQuota.quotaSnapshot.source = "local-estimate";
  assert.equal(isAccountExcluded(restoredQuota, block, NOW + 60000), true, "predictions cannot clear confirmed exhaustion");
  restoredQuota.quotaSnapshot.source = "local";
  restoredQuota.quotaSnapshot.session.resetsAt = NOW / 1000;
  assert.equal(isAccountExcluded(restoredQuota, block, NOW + 60000), true, "an inferred reset is not a fresh available balance");
  assert.deepEqual(rankAccounts([account("a"), account("b", 10, 1000), account("c", 10, 500), account("d", 5)], "a", {}, NOW).map((x) => x.account.id), ["c", "b", "d"]);
  const bottleneck = account("low-week", 1); bottleneck.quotaSnapshot.weekly.usedPercent = 95;
  assert.equal(rankAccounts([bottleneck, account("balanced", 40)], "a", {}, NOW)[0].account.id, "balanced");
  const plus = account("plus", 95); plus.identity.planType = "Plus";
  const plusEarlier = account("plus-earlier", 95, 500); plusEarlier.quotaSnapshot.planType = "plus";
  const business5h = account("business-5h", 70); business5h.identity.planType = "team"; business5h.quotaSnapshot.session.windowMinutes = 300;
  const businessWeek = account("business-week", 0); businessWeek.identity.planType = "Business";
  businessWeek.quotaSnapshot.session = null; businessWeek.quotaSnapshot.weekly.windowMinutes = 10080;
  const businessUnknown = account("business-unknown", 0); businessUnknown.identity.planType = "team";
  delete businessUnknown.quotaSnapshot.session; businessUnknown.quotaSnapshot.weekly.windowMinutes = 10080;
  const pro = account("pro", 0); pro.identity.planType = "pro";
  const preferred = rankAccounts([pro, businessUnknown, businessWeek, business5h, plus, plusEarlier], "a", {}, NOW);
  assert.deepEqual(preferred.map((item) => item.account.id), ["plus-earlier", "plus", "business-5h", "business-week", "business-unknown", "pro"]);
  assert.deepEqual(preferred.map((item) => item.priority), [0, 0, 1, 2, 3, 4]);
  assert.deepEqual(rankAccounts([plus, business5h, businessWeek], "a", { plus: NOW + 30 * 60000 }, NOW).map((item) => item.account.id), ["business-5h", "business-week"]);
  const priorityRecovery = fixture(); priorityRecovery.accounts[1].identity.planType = "team";
  priorityRecovery.accounts[1].quotaSnapshot.session.windowMinutes = 300;
  priorityRecovery.accounts[2].identity.planType = "plus";
  await priorityRecovery.recovery.tick(); assert.equal(priorityRecovery.stats().activeId, "c", "recovery selects Plus before higher-quota Business");
  const resetCandidate = account("reset", 100, -10);
  resetCandidate.quotaSnapshot.weekly.usedPercent = 15;
  resetCandidate.quotaSnapshot.session.windowMinutes = 300;
  resetCandidate.quotaSnapshot.checkedAt = new Date(NOW - 2 * 86400000).toISOString();
  const resetRank = rankAccounts([resetCandidate], "a", {}, NOW)[0];
  assert.equal(resetRank.remaining, 85); assert.equal(resetRank.inferred, true); assert.ok(resetRank.reset > NOW);
  const bad = [{ ...account("reauth"), needsReauth: true }, account("empty", 100)];
  const unknown = account("unknown"); unknown.quotaSnapshot.session.usedPercent = null;
  const stale = account("stale"); stale.quotaSnapshot.checkedAt = new Date(NOW - 7 * 86400000 - 1).toISOString();
  assert.equal(rankAccounts(bad, "a", {}, NOW).length, 0);
  assert.equal(rankAccounts([unknown, stale], "a", {}, NOW).length, 2, "unknown or stale data is eligible only for live-checked fallback");
  assert.equal(rankAccounts([account("blocked")], "a", { blocked: NOW + 30 * 60000 }, NOW).length, 0);
  for (const used of [98, 99, 100]) {
    const low = account(`low-${used}`, used); low.identity.planType = "business";
    assert.equal(rankAccounts([low], "a", {}, NOW).length, 0, "skip every unreset window with at most 2% remaining");
    low.quotaSnapshot.session.resetsAt = NOW / 1000 - 1;
    assert.equal(rankAccounts([low], "a", {}, NOW).length, 0, "a session reset cannot override a low unreset week");
    low.quotaSnapshot.weekly.usedPercent = 25;
    assert.equal(rankAccounts([low], "a", {}, NOW)[0].remaining, 75, "a past reset lifts only its own low-quota block");
    low.quotaSnapshot.session.resetsAt = null;
    assert.equal(rankAccounts([low], "a", {}, NOW).length, 0, "an unknown reset cannot excuse a known low balance");
  }
  assert.equal(rankAccounts([account("above-threshold", 97.99)], "a", {}, NOW).length, 1);
  const missingBusiness = businessWithoutQuota("missing-business");
  const fallbackRank = rankAccounts([missingBusiness, pro, businessWeek, business5h, plus], "a", {}, NOW);
  assert.deepEqual(fallbackRank.map((item) => item.account.id), ["plus", "business-5h", "business-week", "missing-business", "pro"]);
  assert.equal(fallbackRank.find(item => item.account.id === missingBusiness.id).remaining, null, "unknown quota must not be represented as available quota");
  const missingPlus = { ...businessWithoutQuota("missing-plus"), identity: { userId: "workspace-missing-plus", planType: "plus" } };
  const missingOther = { ...businessWithoutQuota("missing-other"), identity: { userId: "workspace-missing-other", planType: "pro" } };
  assert.deepEqual(rankAccounts([missingBusiness, missingOther, missingPlus, businessWeek, business5h, plus], "a", {}, NOW)
    .map(item => item.account.id), ["plus", "missing-plus", "business-5h", "business-week", "missing-business", "missing-other"]);
  const soonPlus = clone(plusEarlier), laterPlus = clone(plus);
  soonPlus.quotaSnapshot.session.usedPercent = 95; soonPlus.quotaSnapshot.weekly.usedPercent = 95;
  laterPlus.quotaSnapshot.session.usedPercent = 5; laterPlus.quotaSnapshot.weekly.usedPercent = 5;
  assert.deepEqual(rankAccounts([laterPlus, soonPlus, missingPlus, business5h], "a", {}, NOW).map(item => item.account.id),
    ["plus-earlier", "plus", "missing-plus", "business-5h"], "plan precedes reset time, and sooner reset precedes a larger balance");
  laterPlus.quotaSnapshot.session.resetsAt = soonPlus.quotaSnapshot.session.resetsAt;
  assert.equal(rankAccounts([soonPlus, laterPlus], "a", {}, NOW)[0].account.id, laterPlus.id, "equal resets prefer more remaining quota");
  const unknownPlusRecovery = fixture(); unknownPlusRecovery.accounts[1] = clone(business5h);
  unknownPlusRecovery.accounts[2] = clone(missingPlus);
  await unknownPlusRecovery.recovery.tick();
  assert.equal(unknownPlusRecovery.stats().activeId, "missing-plus", "an unverified Plus is attempted before a recorded Business");
  const soonRecovery = fixture(); soonRecovery.accounts[1] = clone(soonPlus); soonRecovery.accounts[2] = clone(plus);
  soonRecovery.accounts[2].quotaSnapshot.session.usedPercent = 5;
  soonRecovery.accounts[2].quotaSnapshot.weekly.usedPercent = 5;
  await soonRecovery.recovery.tick();
  assert.equal(soonRecovery.stats().activeId, "plus-earlier", "recovery dispatch follows reset-first ranking");
  for (const planType of ["plus", "team", "pro", ""]) {
    const other = businessWithoutQuota("other"); other.identity.planType = planType;
    assert.equal(rankAccounts([other], "a", {}, NOW).length, 1, "missing quota does not mean exhausted quota");
    assert.equal(rankAccounts([other], "a", { other: quotaExclusion(other, null, NOW) }, NOW).length, 0, "confirmed unknown-reset exhaustion still excludes all plans");
  }
  assert.equal(rankAccounts([{ ...missingPlus, identity: { planType: "plus" } }], "a", {}, NOW).length, 0, "live account identity must be verifiable");
  const noReset = { ...account("no-reset"), identity: { userId: "workspace-no-reset", planType: "plus" } };
  noReset.quotaSnapshot.session.resetsAt = null;
  assert.equal(rankAccounts([noReset], "a", {}, NOW)[0].priority, 0);
  noReset.quotaSnapshot.weekly.usedPercent = 99;
  assert.equal(rankAccounts([noReset], "a", {}, NOW).length, 0, "unknown reset cannot conceal another depleted window");
  for (const snapshot of [
    { schemaVersion: 2, source: "unavailable", session: null, weekly: null },
    { schemaVersion: 2, source: "local", session: null, weekly: null },
    { ...account("partial").quotaSnapshot, session: { usedPercent: null } },
  ]) {
    const partial = { ...missingBusiness, quotaSnapshot: snapshot };
    assert.equal(rankAccounts([partial], "a", {}, NOW)[0].priority, 3);
    partial.quotaSnapshot.weekly = { usedPercent: 98, resetsAt: NOW / 1000 + 86400 };
    assert.equal(rankAccounts([partial], "a", {}, NOW).length, 0, "partial/unavailable quota cannot conceal a low known window");
  }
  assert.equal(rankAccounts([missingBusiness], missingBusiness.id, {}, NOW).length, 0);
  assert.equal(rankAccounts([{ ...missingBusiness, needsReauth: true }], "a", {}, NOW).length, 0);
  assert.equal(rankAccounts([missingBusiness], "a", { [missingBusiness.id]: NOW + 1000 }, NOW).length, 0);
  const staleBusiness = { ...stale, identity: { ...stale.identity, planType: "team" } };
  assert.equal(rankAccounts([staleBusiness], "a", {}, NOW)[0].priority, 3, "stale snapshots preserve the account's plan group");
  staleBusiness.quotaSnapshot.source = "unavailable";
  assert.equal(rankAccounts([staleBusiness], "a", {}, NOW)[0].remaining, null);
  staleBusiness.quotaSnapshot.weekly.usedPercent = 100;
  assert.equal(rankAccounts([staleBusiness], "a", {}, NOW).length, 0, "stale data cannot override a known unreset exhausted window");
  assert.equal(isQuotaFailure(failed(), NOW - 1), true);
  for (const code of ["rateLimitExceeded", "unauthorized", "sessionBudgetExceeded", "internalServerError"]) {
    const sample = failed(); sample.turns[0].error.codexErrorInfo = code;
    assert.equal(isQuotaFailure(sample), false, code);
  }
  const cancelled = failed(); cancelled.turns[0].status = "interrupted"; assert.equal(isQuotaFailure(cancelled), false);
  const workspaceEmpty = failed(); workspaceEmpty.turns[0].error = { message: "Your workspace is out of credits. Add credits to continue.", additionalDetails: null };
  assert.equal(isQuotaFailure(workspaceEmpty, NOW - 1), true, "native workspace exhaustion can omit codexErrorInfo");
  assert.equal(isQuotaFailure(workspaceEmpty, NOW + 1), false, "old workspace failures remain excluded");
  for (const status of ["completed", "interrupted", "inProgress"]) {
    const sample = clone(workspaceEmpty); sample.turns[0].status = status;
    assert.equal(isQuotaFailure(sample), false, `workspace message in ${status} turn is not a quota failure`);
  }
  for (const message of ["429 Too Many Requests", "Your API billing account is out of credits.", "Tool failed: Your workspace is out of credits. Add credits to continue."]) {
    const sample = clone(workspaceEmpty); sample.turns[0].error.message = message;
    assert.equal(isQuotaFailure(sample), false, "do not broaden message fallback to other billing/tool errors");
  }
  const explicitOtherError = clone(workspaceEmpty); explicitOtherError.turns[0].error.codexErrorInfo = "unauthorized";
  assert.equal(isQuotaFailure(explicitOtherError), false, "an explicit non-quota error overrides message fallback");
  const plusEmpty = failed();
  plusEmpty.turns[0].error = { message: "You’ve hit your usage limit. Upgrade to Pro (https://chatgpt.com/explore/pro), visit https://chatgpt.com/codex/settings/usage to purchase more credits or try again at 10:12 PM.", additionalDetails: null };
  assert.equal(isQuotaFailure(plusEmpty, NOW - 1), true, "observed Plus exhaustion omits codexErrorInfo too");
  const straightQuote = clone(plusEmpty); straightQuote.turns[0].error.message = straightQuote.turns[0].error.message.replace("’", "'");
  assert.equal(isQuotaFailure(straightQuote), true);
  assert.equal(isQuotaFailure(plusEmpty, NOW + 1), false, "historical Plus failures remain excluded");
  for (const status of ["completed", "interrupted", "inProgress"]) {
    const sample = clone(plusEmpty); sample.turns[0].status = status;
    assert.equal(isQuotaFailure(sample), false, `Plus message in ${status} turn must not trigger recovery`);
  }
  for (const message of ["You’ve hit your usage limit.", "Tool failed: " + plusEmpty.turns[0].error.message,
    plusEmpty.turns[0].error.message.replace("chatgpt.com/explore", "example.com/explore")]) {
    const sample = clone(plusEmpty); sample.turns[0].error.message = message;
    assert.equal(isQuotaFailure(sample), false, "only the observed native template is accepted");
  }
  const plusWrongCode = clone(plusEmpty); plusWrongCode.turns[0].error.codexErrorInfo = "unauthorized";
  assert.equal(isQuotaFailure(plusWrongCode), false);
  const currentPlusEmpty = failed();
  currentPlusEmpty.turns[0].error = { message: "You’ve hit your usage limit. Upgrade to Pro (https://chatgpt.com/explore/pro), visit https://chatgpt.com/settings/usage to purchase more credits or try again at 11:46 PM.", additionalDetails: null };
  for (const code of [undefined, null, "other"]) {
    const sample = clone(currentPlusEmpty);
    if (code !== undefined) sample.turns[0].error.codexErrorInfo = code;
    assert.equal(isQuotaFailure(sample, NOW - 1), true, "current desktop usage URL must trigger recovery without a specific error code");
    assert.equal(recoveryJob(sample, NOW - 1)?.turnId, "failed-turn");
  }
  assert.equal(isQuotaFailure(currentPlusEmpty, NOW + 1), false, "current URL must not revive historical failures");
  for (const message of ["Tool failed: " + currentPlusEmpty.turns[0].error.message,
    currentPlusEmpty.turns[0].error.message.replace("chatgpt.com/settings", "example.com/settings"),
    currentPlusEmpty.turns[0].error.message.replace("/settings/usage", "/unexpected/settings/usage")]) {
    const sample = clone(currentPlusEmpty); sample.turns[0].error.message = message;
    assert.equal(isQuotaFailure(sample), false, "current URL fallback must retain the native error boundary");
  }
  const currentPlusWrongCode = clone(currentPlusEmpty); currentPlusWrongCode.turns[0].error.codexErrorInfo = "unauthorized";
  assert.equal(isQuotaFailure(currentPlusWrongCode), false);
  const compactPrefix = "Error running remote compact task: ";
  const compactEmpty = clone(workspaceEmpty);
  compactEmpty.turns[0].error.message = compactPrefix + workspaceEmpty.turns[0].error.message;
  for (const original of [workspaceEmpty, plusEmpty, currentPlusEmpty]) {
    const sample = clone(original);
    sample.turns[0].error.message = compactPrefix + original.turns[0].error.message;
    for (const code of [undefined, null, "other"]) {
      sample.turns[0].error.codexErrorInfo = code;
      assert.equal(isQuotaFailure(sample, NOW - 1), true, "native remote compaction quota failures can omit their error code");
      assert.equal(recoveryJob(sample, NOW - 1)?.turnId, "failed-turn");
    }
    assert.equal(isQuotaFailure(sample, NOW + 1), false, "old compact failures remain excluded");
    sample.turns[0].error.codexErrorInfo = "unauthorized";
    assert.equal(isQuotaFailure(sample), false, "an explicit non-quota code still overrides wrapped quota text");
  }
  for (const status of ["completed", "interrupted", "inProgress"]) {
    const sample = clone(compactEmpty); sample.turns[0].status = status;
    assert.equal(recoveryJob(sample), null, "only failed compact turns can start recovery");
  }
  const retriedCompact = clone(compactEmpty); retriedCompact.thread.status.type = "active";
  assert.equal(recoveryJob(retriedCompact), null, "never switch a task already retried by the user");
  for (const message of ["connection closed", "429 Too Many Requests", "Your API billing account is out of credits.",
    "Tool failed: " + workspaceEmpty.turns[0].error.message, compactEmpty.turns[0].error.message]) {
    const sample = clone(compactEmpty); sample.turns[0].error.message = compactPrefix + message;
    assert.equal(isQuotaFailure(sample), false, "compaction prefix must not accept arbitrary errors or nested wrappers");
  }
  assert.equal(isQuotaFailure(failed(), NOW + 1), false);
  // Auth revocation fallback: strictly matches native refresh-token revocation errors without widening isQuotaFailure.
  const revokedTurn = (msg = "Your access token could not be refreshed because your refresh token was revoked. Please log out and sign in again.", code = "unauthorized") => ({
    thread: { id: "task", kind: "codex", hostId: "local", status: { type: "systemError" } },
    turns: [{ id: "revoked-turn", status: "failed", completedAt: NOW / 1000, error: { message: msg, ...(code === undefined ? {} : { codexErrorInfo: code }) } }],
  });
  for (const msg of [
    "Your access token could not be refreshed because your refresh token was revoked. Please log out and sign in again.",
    "Your access token could not be refreshed because your refresh token has expired. Please log out and sign in again.",
    "Your access token could not be refreshed because your refresh token was already used. Please log out and sign in again.",
    "Error running remote compact task: Your access token could not be refreshed because your refresh token was revoked. Please log out and sign in again.",
  ]) {
    assert.equal(isQuotaFailure(revokedTurn(msg), NOW - 1), false, "auth revocation never misclassifies as quota failure");
    assert.equal(isAuthRevocationFailure(revokedTurn(msg), NOW - 1), true, "matches native auth revocation message");
    assert.equal(recoveryJob(revokedTurn(msg), NOW - 1)?.authRevoked, true);
  }
  const snakeRevoked = revokedTurn();
  snakeRevoked.turns[0].error = { message: snakeRevoked.turns[0].error.message, codex_error_info: "unauthorized" };
  assert.equal(isAuthRevocationFailure(snakeRevoked, NOW - 1), true, "supports snake_case codex_error_info");
  assert.equal(isAuthRevocationFailure(revokedTurn("401 Unauthorized", "unauthorized"), NOW - 1), false, "bare unauthorized never triggers revocation switch");
  assert.equal(isAuthRevocationFailure(revokedTurn(), NOW + 1), false, "historical revocation turns stay excluded");
  const completedRevoked = revokedTurn(); completedRevoked.turns[0].status = "completed";
  assert.equal(isAuthRevocationFailure(completedRevoked, NOW - 1), false);

  // End-to-end auth revocation recovery (including requireSourceLimit / macOS confirmation path)
  const revokedUnconfirmed = fixture();
  revokedUnconfirmed.results.set("task", revokedTurn());
  revokedUnconfirmed.deps.requireSourceLimit = true;
  revokedUnconfirmed.deps.verifySourceRevoked = async () => false;
  await revokedUnconfirmed.recovery.tick();
  assert.equal(revokedUnconfirmed.stats().switches, 0, "unconfirmed revocation does not switch");
  assert.equal(revokedUnconfirmed.recovery.getStatus().state, "waiting");

  const revokedPrompts = [];
  let revokedWarningDetails = null;
  let revokedMarked = null;
  let sourceUsageCalls = 0;
  const revokedRecovery = fixture({
    beforeSwitch: async (details) => { revokedWarningDetails = details; return "elapsed"; },
  });
  revokedRecovery.results.set("task", revokedTurn());
  revokedRecovery.deps.requireSourceLimit = true;
  revokedRecovery.deps.verifySourceRevoked = async (id) => { assert.equal(id, "a"); return true; };
  revokedRecovery.deps.markSourceRevoked = async (id) => {
    revokedMarked = id;
    revokedRecovery.accounts.find((a) => a.id === id).needsReauth = true;
  };
  const origRevokedUsage = revokedRecovery.bridge.readUsage;
  revokedRecovery.bridge.readUsage = async (...args) => {
    if (revokedRecovery.stats().activeId === "a") sourceUsageCalls++;
    return origRevokedUsage(...args);
  };
  const origRevokedContinue = revokedRecovery.bridge.continueThread;
  revokedRecovery.bridge.continueThread = async (id, prompt, ...rest) => {
    revokedPrompts.push(prompt);
    return origRevokedContinue(id, prompt, ...rest);
  };
  for (let i = 0; i < 5; i++) await revokedRecovery.recovery.tick();
  assert.equal(sourceUsageCalls, 0, "auth revocation path skips source quota exhaustion check");
  assert.equal(revokedWarningDetails?.authRevoked, true, "countdown receives authRevoked flag");
  assert.equal(revokedMarked, "a", "revoked source account is marked needsReauth");
  assert.equal(revokedRecovery.accounts[0].needsReauth, true);
  assert.equal(revokedRecovery.stats().switches, 1);
  assert.equal(revokedRecovery.stats().activeId, "b");
  assert.deepEqual(revokedPrompts, [AUTH_REVOKED_CONTINUE_PROMPT], "sends auth-revocation continuation prompt");
  assert.equal(revokedRecovery.recovery.getStatus().state, "resumed");
  assert.equal(canRestart({ threads: [{ kind: "codex", hostId: "local", status: "active" }] }), false);
  assert.equal(canRestart({ threads: Array(50).fill({}) }), false);

  const happy = fixture();
  await happy.recovery.tick(); assert.equal(happy.stats().switches, 1);
  await happy.recovery.tick(); assert.equal(happy.stats().sends, 1);
  assert.deepEqual(happy.stats().opened, [], "only open a task after confirming its new turn");
  await happy.recovery.tick(); await happy.recovery.tick(); await happy.recovery.tick();
  assert.equal(happy.stats().sends, 1); assert.equal(happy.stats().switches, 1);
  assert.equal(happy.recovery.getStatus().state, "resumed");
  assert.deepEqual(happy.stats().opened, ["task"]);

  const navigationFailed = fixture({ navigationError: true });
  for (let i = 0; i < 5; i++) await navigationFailed.recovery.tick();
  assert.equal(navigationFailed.recovery.getStatus().state, "resumed", "page navigation failure must not fail task recovery");
  assert.match(navigationFailed.recovery.getStatus().message, /页面未能自动打开/);
  assert.equal(navigationFailed.stats().sends, 1);
  assert.deepEqual(navigationFailed.stats().opened, ["task"], "navigation errors do not cause repeated focus attempts");
  const optionalNavigation = fixture(); delete optionalNavigation.bridge.openThread;
  for (let i = 0; i < 5; i++) await optionalNavigation.recovery.tick();
  assert.equal(optionalNavigation.recovery.getStatus().state, "resumed");

  const workspaceRecovery = fixture(); workspaceRecovery.results.set("task", workspaceEmpty);
  await workspaceRecovery.recovery.tick(); await workspaceRecovery.recovery.tick();
  assert.equal(workspaceRecovery.stats().switches, 1); assert.equal(workspaceRecovery.stats().sends, 1);

  const plusRecovery = fixture(); plusRecovery.results.set("task", plusEmpty);
  plusRecovery.accounts[0].quotaSnapshot.session.usedPercent = 99;
  plusRecovery.accounts[0].quotaSnapshot.weekly.usedPercent = 36;
  await plusRecovery.recovery.tick(); await plusRecovery.recovery.tick();
  assert.equal(plusRecovery.stats().warnings, 1, "Plus exhaustion starts the cancellable countdown even when the widget still has 1% remaining");
  assert.equal(plusRecovery.stats().switches, 1); assert.equal(plusRecovery.stats().sends, 1);
  const currentPlusRecovery = fixture(); currentPlusRecovery.results.set("task", currentPlusEmpty);
  for (let i = 0; i < 5; i++) await currentPlusRecovery.recovery.tick();
  assert.equal(currentPlusRecovery.stats().warnings, 1, "current desktop error starts the cancellable countdown");
  assert.equal(currentPlusRecovery.stats().switches, 1);
  assert.equal(currentPlusRecovery.stats().sends, 1, "current desktop error resumes the failed task exactly once");
  assert.equal(currentPlusRecovery.recovery.getStatus().state, "resumed");
  const compactRecovery = fixture(); compactRecovery.results.set("task", compactEmpty);
  compactRecovery.accounts[0].quotaSnapshot.session.usedPercent = 91;
  compactRecovery.accounts[0].quotaSnapshot.weekly.usedPercent = 68;
  for (let i = 0; i < 5; i++) await compactRecovery.recovery.tick();
  assert.equal(compactRecovery.stats().warnings, 1, "compaction exhaustion starts the countdown even with 9% still shown");
  assert.equal(compactRecovery.stats().switches, 1);
  assert.equal(compactRecovery.stats().sends, 1, "resume the failed compact turn exactly once");
  assert.equal(compactRecovery.recovery.getStatus().state, "resumed");
  const compactCancelled = fixture({ beforeSwitch: async () => "cancelled" });
  compactCancelled.results.set("task", compactEmpty);
  for (let i = 0; i < 3; i++) await compactCancelled.recovery.tick();
  assert.equal(compactCancelled.stats().warnings, 1, "dismissed compact recovery must not repeat the countdown");
  assert.equal(compactCancelled.stats().switches, 0);
  assert.equal(compactCancelled.stats().sends, 0);
  const noFailureAt99 = fixture(); noFailureAt99.accounts[0].quotaSnapshot.session.usedPercent = 99;
  noFailureAt99.results.get("task").turns[0].status = "completed";
  await noFailureAt99.recovery.tick();
  assert.equal(noFailureAt99.stats().switches, 0, "99% usage alone never triggers account rotation");

  const unchangedSummary = { threads: [{ id: "task", kind: "codex", hostId: "local", updatedAt: NOW / 1000, status: "idle" }] };
  const delayedFailure = fixture({ list: unchangedSummary });
  delayedFailure.results.get("task").turns[0].status = "inProgress";
  await delayedFailure.recovery.tick();
  delayedFailure.results.set("task", failed()); delayedFailure.advance(3000);
  await delayedFailure.recovery.tick();
  assert.equal(delayedFailure.stats().warnings, 1, "an in-progress detail cannot be cached after a terminal list status");
  const staleSummary = fixture({ list: unchangedSummary });
  staleSummary.results.get("task").turns[0].status = "completed";
  await staleSummary.recovery.tick(); staleSummary.results.set("task", failed()); staleSummary.advance(30000);
  await staleSummary.recovery.tick();
  assert.equal(staleSummary.stats().warnings, 1, "unchanged sidebar metadata cannot retain an old result forever");

  const scanReconnect = fixture(); scanReconnect.results.get("task").turns[0].status = "completed";
  const connectedList = scanReconnect.bridge.listThreads;
  scanReconnect.bridge.listThreads = async () => { throw new Error("Codex 本地接口连接失败。"); };
  await scanReconnect.recovery.tick(); assert.equal(scanReconnect.recovery.getStatus().state, "attention");
  scanReconnect.bridge.listThreads = connectedList;
  await scanReconnect.recovery.tick();
  assert.equal(scanReconnect.recovery.getStatus().state, "watching", "successful scan clears a stale connection failure");
  assert.equal(scanReconnect.stats().switches, 0); assert.equal(scanReconnect.stats().sends, 0);

  const goal = { threadId: "task", goalId: "goal-1", objectiveHash: "original-goal", status: "usageLimited",
    tokenBudget: 10000, tokensUsed: 1200, timeUsedSeconds: 36, createdAt: NOW - 60000, updatedAt: NOW };
  for (const status of ["paused", "blocked", "complete", "budgetLimited"]) {
    assert.equal(recoveryJob({ ...failed(), goal: { ...goal, status } }), null, `do not resume ${status} goals even with a quota-failed turn`);
  }
  assert.equal(recoveryJob({ ...failed(), goal: { ...goal, tokensUsed: 10000 } }), null);
  assert.equal(recoveryJob({ ...failed(), goal }, NOW + 1), null, "do not resume old stopped goals");

  const goalBatch = fixture();
  let goalResumes = 0;
  goalBatch.results.set("task", { ...failed(), goal: clone(goal) });
  goalBatch.results.set("second", { ...failed("second"), turns: [], goal: { ...goal, threadId: "second", goalId: "goal-2" } });
  goalBatch.bridge.listGoals = async () => [...goalBatch.results.values()].map((value) => value.goal);
  goalBatch.bridge.resumeGoal = async (id, expected, allowed) => {
    assert.equal(await allowed(), true); assert.equal(expected.status, "usageLimited");
    goalResumes++; goalBatch.results.get(id).goal.status = "active";
  };
  for (let i = 0; i < 6; i++) await goalBatch.recovery.tick();
  assert.equal(goalBatch.stats().switches, 1); assert.equal(goalResumes, 2); assert.equal(goalBatch.stats().sends, 2);
  assert.equal(goalBatch.recovery.getStatus().state, "resumed");
  assert.equal(goalBatch.results.get("task").goal.tokensUsed, 1200);

  const goalChanged = fixture({ beforeSwitch: async () => { goalChanged.results.get("task").goal.status = "paused"; return "elapsed"; } });
  goalChanged.results.get("task").goal = clone(goal);
  await goalChanged.recovery.tick(); assert.equal(goalChanged.stats().switches, 0, "manual goal pause cancels countdown recovery");
  const replacedGoal = fixture(); replacedGoal.results.get("task").goal = clone(goal);
  await replacedGoal.recovery.tick(); replacedGoal.results.get("task").goal.goalId = "replacement";
  await replacedGoal.recovery.tick(); assert.equal(replacedGoal.stats().sends, 0);

  const goalUnconfirmed = fixture(); goalUnconfirmed.results.get("task").goal = clone(goal);
  goalUnconfirmed.bridge.resumeGoal = async () => {}; // Faulty adapter: a new turn alone must not count as goal recovery.
  for (let i = 0; i < 4; i++) await goalUnconfirmed.recovery.tick();
  assert.equal(goalUnconfirmed.recovery.getStatus().state, "attention");
  assert.equal(goalUnconfirmed.stats().sends, 1);
  const goalUncertain = fixture(); goalUncertain.results.get("task").goal = clone(goal);
  goalUncertain.bridge.resumeGoal = async () => {
    goalUncertain.results.get("task").goal.status = "active";
    goalUncertain.results.get("task").goal.updatedAt += 1000;
    throw new Error("lost response after activation");
  };
  for (let i = 0; i < 6; i++) await goalUncertain.recovery.tick();
  assert.equal(goalUncertain.stats().sends, 0); assert.equal(goalUncertain.recovery.getStatus().state, "attention");
  assert.equal(goalUncertain.stats().switches, 1, "activation timestamp changes must not retry an uncertain goal");

  const betweenTurns = fixture();
  betweenTurns.results.set("other", { ...failed("other"), turns: [{ id: "last-completed", status: "completed" }],
    goal: { ...goal, threadId: "other", status: "active" } });
  betweenTurns.bridge.listGoals = async () => [betweenTurns.results.get("other").goal];
  await betweenTurns.recovery.tick();
  assert.equal(betweenTurns.stats().switches, 0, "an active goal between turns prevents restart");

  const goalOnlyUpdate = fixture({ list: { threads: [] } });
  goalOnlyUpdate.results.get("task").goal = clone(goal);
  goalOnlyUpdate.results.get("task").turns = [];
  goalOnlyUpdate.deps.getLocalThreads = async () => [{ id: "task", updatedAt: (NOW - 86400000) / 1000 }];
  goalOnlyUpdate.bridge.listGoals = async () => [goalOnlyUpdate.results.get("task").goal];
  await goalOnlyUpdate.recovery.tick();
  assert.equal(goalOnlyUpdate.stats().switches, 1, "goal update finds a stopped task outside the recent thread page without a failed turn");

  const gated = fixture();
  let releaseWarning, shownWarning;
  const shown = new Promise((resolve) => { shownWarning = resolve; });
  gated.deps.beforeSwitch = (_details, signal) => new Promise((resolve) => {
    releaseWarning = resolve; shownWarning(); signal.addEventListener("abort", () => resolve("cancelled"));
  });
  const gatedTick = gated.recovery.tick(); await shown;
  assert.equal(gated.stats().switches, 0, "no switch or auth mutation while the warning is open");
  assert.equal(gated.recovery.getStatus().state, "countdown");
  gated.recovery.configure(false, null); await gatedTick;
  assert.equal(gated.stats().switches, 0, "disabling closes the pending warning");
  releaseWarning("elapsed");

  const cancelledWarning = fixture({ beforeSwitch: async () => "cancelled" });
  await cancelledWarning.recovery.tick(); await cancelledWarning.recovery.tick();
  assert.equal(cancelledWarning.stats().switches, 0); assert.equal(cancelledWarning.stats().warnings, 1);
  const afterCancelRestart = createAutoRecovery(cancelledWarning.deps);
  afterCancelRestart.configure(true, NOW - 1000); await afterCancelRestart.tick();
  assert.equal(cancelledWarning.stats().warnings, 1, "cancellation survives an application restart");
  cancelledWarning.results.set("task", failed("task", "later-failure")); cancelledWarning.advance(1000);
  await afterCancelRestart.tick(); assert.equal(cancelledWarning.stats().warnings, 2, "a new failure still receives a warning");
  const warningFailed = fixture({ beforeSwitch: async () => "unavailable" });
  await warningFailed.recovery.tick(); await warningFailed.recovery.tick();
  assert.equal(warningFailed.stats().switches, 0); assert.equal(warningFailed.stats().warnings, 1);

  const changedAccount = fixture({ beforeSwitch: async () => { changedAccount.setActive("c"); return "elapsed"; } });
  await changedAccount.recovery.tick(); assert.equal(changedAccount.stats().switches, 0);
  const changedTarget = fixture({ beforeSwitch: async () => { changedTarget.accounts[1].needsReauth = true; return "elapsed"; } });
  await changedTarget.recovery.tick(); assert.equal(changedTarget.stats().switches, 0);
  const continuedDuringWarning = fixture({ beforeSwitch: async () => {
    continuedDuringWarning.results.set("task", { thread: failed().thread, turns: [{ id: "manual-completed", status: "completed" }] });
    return "elapsed";
  } });
  await continuedDuringWarning.recovery.tick(); assert.equal(continuedDuringWarning.stats().switches, 0);
  const busyAfterWarning = fixture({ beforeSwitch: async () => {
    busyAfterWarning.results.set("other", { thread: { ...failed("other").thread, status: { type: "active" } }, turns: [] });
    return "elapsed";
  } });
  await busyAfterWarning.recovery.tick(); assert.equal(busyAfterWarning.stats().switches, 0);
  assert.equal(busyAfterWarning.recovery.getStatus().state, "waiting");

  const timer = countdownFixture(), abort = new AbortController();
  const timerResult = timer.countdown.request({ targetLabel: "Test account", taskCount: 2 }, abort.signal);
  timer.advance(8000); assert.equal(timer.window().shown, false);
  assert.equal(timer.countdown.ready({}), null); assert.equal(timer.countdown.cancel({}), false);
  assert.equal(timer.countdown.ready(timer.window().webContents).seconds, 30);
  timer.advance(COUNTDOWN_MS - 250); assert.equal(timer.window().destroyed, false);
  timer.advance(250); assert.equal(await timerResult, "elapsed"); assert.equal(timer.window().destroyed, true);
  for (const seconds of [1, 7, 60, 300]) {
    const custom = countdownFixture(() => seconds);
    const result = custom.countdown.request({}, new AbortController().signal);
    custom.advance(8000);
    assert.equal(custom.countdown.ready(custom.window().webContents).seconds, seconds, "full configured duration starts only after readiness");
    custom.advance(seconds * 1000 - 250);
    assert.equal(custom.window().destroyed, false, "no early switch at a custom duration");
    assert.equal(custom.countdown.ready(custom.window().webContents).seconds, 1, "duplicate ready does not restart the timer");
    custom.advance(250); assert.equal(await result, "elapsed");
  }
  let configuredSeconds = 30;
  const editedTimer = countdownFixture(() => configuredSeconds);
  const originalCountdown = editedTimer.countdown.request({}, new AbortController().signal);
  configuredSeconds = 5;
  assert.equal(editedTimer.countdown.ready(editedTimer.window().webContents).seconds, 30, "settings cannot shorten a pending warning");
  editedTimer.advance(2000);
  assert.equal(editedTimer.countdown.ready(editedTimer.window().webContents).seconds, 28);
  editedTimer.advance(28000); assert.equal(await originalCountdown, "elapsed");
  const nextCountdown = editedTimer.countdown.request({ usesReset: true }, new AbortController().signal);
  assert.equal(editedTimer.countdown.ready(editedTimer.window().webContents).seconds, 5, "next warning uses the new duration, including reset-card warnings");
  assert.equal(editedTimer.countdown.cancel(editedTimer.window().webContents), true);
  editedTimer.advance(5000); assert.equal(await nextCountdown, "cancelled");
  const manualTimer = countdownFixture();
  const manualResult = manualTimer.countdown.request({}, new AbortController().signal);
  manualTimer.countdown.ready(manualTimer.window().webContents); manualTimer.advance(5000);
  assert.equal(manualTimer.countdown.cancel(manualTimer.window().webContents), true);
  manualTimer.advance(15000); assert.equal(await manualResult, "cancelled");
  for (const action of ["close", "abort", "crash", "no-renderer", "sleep"]) {
    const t = countdownFixture(), control = new AbortController();
    const result = t.countdown.request({}, control.signal);
    if (action !== "no-renderer") t.countdown.ready(t.window().webContents);
    if (action === "close") t.window().destroy();
    if (action === "abort") control.abort();
    if (action === "crash") t.window().webContents.emit("render-process-gone");
    if (action === "no-renderer") t.advance(10000);
    if (action === "sleep") t.jump(20000);
    assert.equal(await result, ["close", "abort"].includes(action) ? "cancelled" : "unavailable", action);
  }

  const busy = fixture({ list: { pinnedThreads: [{ id: "other", kind: "codex", hostId: "local", status: "active" }] } });
  await busy.recovery.tick(); assert.equal(busy.stats().switches, 0); assert.equal(busy.recovery.getStatus().state, "waiting");
  const unavailable = fixture(); unavailable.accounts[1].needsReauth = true; unavailable.accounts[2].quotaSnapshot = null;
  unavailable.accounts[2].identity.userId = null;
  await unavailable.recovery.tick(); assert.equal(unavailable.stats().switches, 0);
  const hiddenRunning = fixture();
  hiddenRunning.deps.getLocalThreads = async () => [{ id: "task", updatedAt: NOW / 1000 }, { id: "older-running", updatedAt: NOW / 1000 - 600 }];
  const originalRead = hiddenRunning.bridge.readThread;
  hiddenRunning.bridge.readThread = async (id) => id === "older-running"
    ? { thread: { id, status: { type: "active" } }, turns: [] } : originalRead(id);
  await hiddenRunning.recovery.tick(); assert.equal(hiddenRunning.stats().switches, 0, "older active tasks outside the recent list prevent restart");

  for (const state of ["notLoaded", "active", "unknown", "inProgress", "missing"]) {
    const oldHistory = fixture();
    oldHistory.deps.getLocalThreads = async () => [{ id: "task", updatedAt: NOW / 1000 }, { id: "large-history", updatedAt: NOW / 1000 - 600 }];
    const read = oldHistory.bridge.readThread;
    oldHistory.bridge.readThread = async (id) => {
      assert.notEqual(id, "large-history", "idle checks must not read oversized history"); return read(id);
    };
    oldHistory.bridge.readThreadStatuses = async (ids, anchor) => {
      assert.deepEqual(ids, ["large-history"]); assert.equal(anchor, "task");
      return state === "missing" ? [] : [{ thread: { id: ids[0], status: { type: state === "inProgress" ? "idle" : state } },
        turns: [{ status: state === "inProgress" ? "inProgress" : "completed" }] }];
    };
    await oldHistory.recovery.tick();
    assert.equal(oldHistory.stats().switches, state === "notLoaded" ? 1 : 0, "only confirmed idle status permits switching");
  }

  const disabled = fixture({ disableDuringSwitch: true });
  await disabled.recovery.tick(); await disabled.recovery.tick(); assert.equal(disabled.stats().sends, 0);
  const off = fixture(); off.recovery.configure(false, null); await off.recovery.tick(); assert.equal(off.stats().reads, 0);

  const manual = fixture(); await manual.recovery.tick(); manual.setActive("c"); await manual.recovery.tick(); assert.equal(manual.stats().sends, 0);
  const wrongAuth = fixture({ usage: { accountId: "wrong" } }); await wrongAuth.recovery.tick(); await wrongAuth.recovery.tick(); assert.equal(wrongAuth.stats().sends, 0);
  const retry = fixture();
  retry.bridge.readUsage = async () => ({ accountId: `workspace-${retry.stats().activeId}`, ordinaryUsageAllowed: retry.stats().activeId === "c" });
  await retry.recovery.tick(); await retry.recovery.tick();
  assert.equal(retry.stats().activeId, "c"); assert.equal(retry.stats().sends, 0, "an unavailable candidate never receives a continuation");
  await retry.recovery.tick(); assert.equal(retry.stats().sends, 1);
  assert.equal(retry.stats().warnings, 2, "each fallback account switch requires a new countdown");
  const unknownFallback = fixture();
  unknownFallback.accounts[1].identity.planType = "plus";
  unknownFallback.accounts[2].identity.planType = "plus";
  unknownFallback.accounts.push(businessWithoutQuota("d"));
  unknownFallback.bridge.readUsage = async () => ({ accountId: `workspace-${unknownFallback.stats().activeId}`,
    ordinaryUsageAllowed: unknownFallback.stats().activeId === "d" });
  for (const expected of ["b", "c", "d"]) {
    await unknownFallback.recovery.tick();
    assert.equal(unknownFallback.stats().activeId, expected);
    assert.equal(unknownFallback.stats().sends, 0, "no continuation before live quota approval");
  }
  assert.equal(unknownFallback.stats().warnings, 3, "unknown Business also requires its own countdown");
  const resumedFallback = createAutoRecovery(unknownFallback.deps); resumedFallback.configure(true, NOW - 1000);
  for (let i = 0; i < 3; i++) await resumedFallback.tick();
  assert.equal(unknownFallback.stats().sends, 1);
  assert.equal(resumedFallback.getStatus().state, "resumed", "a restarted recovery can finish the unknown Business attempt");
  const missingQuotaRecovery = fixture();
  missingQuotaRecovery.accounts.splice(1, 2, clone(missingPlus), clone(missingBusiness));
  missingQuotaRecovery.bridge.readUsage = async () => ({ accountId: `workspace-${missingQuotaRecovery.stats().activeId}`,
    ordinaryUsageAllowed: missingQuotaRecovery.stats().activeId === "missing-business" });
  await missingQuotaRecovery.recovery.tick();
  assert.equal(missingQuotaRecovery.stats().activeId, "missing-plus");
  assert.equal(missingQuotaRecovery.stats().sends, 0);
  await missingQuotaRecovery.recovery.tick();
  assert.equal(missingQuotaRecovery.stats().activeId, "missing-business");
  assert.equal(missingQuotaRecovery.stats().stored.excluded["missing-plus"].retryAt, null);
  for (let i = 0; i < 3; i++) await missingQuotaRecovery.recovery.tick();
  assert.equal(missingQuotaRecovery.stats().sends, 1, "only live-verified availability resumes the task");
  missingQuotaRecovery.advance(29 * 60000);
  missingQuotaRecovery.results.set("task", failed("task", "unknown-next-round"));
  const restartedMissing = createAutoRecovery(missingQuotaRecovery.deps); restartedMissing.configure(true, NOW - 1000);
  await restartedMissing.tick();
  assert.equal(missingQuotaRecovery.stats().switches, 2, "an already-rejected unknown account is not tried again in the next round");
  missingQuotaRecovery.advance(2 * 60000);
  await restartedMissing.tick();
  assert.equal(missingQuotaRecovery.stats().switches, 3, "unknown quota is retried after cooldown rather than permanently excluded");
  assert.equal(missingQuotaRecovery.stats().sends, 1, "retry still waits for live verification");
  const skipLow = fixture(); skipLow.accounts[1] = account("b", 98); skipLow.accounts[2] = businessWithoutQuota("c");
  await skipLow.recovery.tick(); assert.equal(skipLow.stats().activeId, "c", "skip near-empty accounts before an unknown Business");
  const noUnknownQuota = fixture({ usage: { ordinaryUsageAllowed: null } });
  noUnknownQuota.accounts.splice(1, 2, businessWithoutQuota("c"));
  await noUnknownQuota.recovery.tick(); await noUnknownQuota.recovery.tick();
  assert.equal(noUnknownQuota.stats().sends, 0, "unknown live availability must never send a continuation");
  const cancelledUnknown = fixture({ beforeSwitch: async () => "cancelled" });
  cancelledUnknown.accounts.splice(1, 2, businessWithoutQuota("c"));
  await cancelledUnknown.recovery.tick(); await cancelledUnknown.recovery.tick();
  assert.equal(cancelledUnknown.stats().switches, 0); assert.equal(cancelledUnknown.stats().warnings, 1);
  const allUnknownEmpty = fixture({ usage: { ordinaryUsageAllowed: false } });
  allUnknownEmpty.accounts.splice(1, 2, businessWithoutQuota("c"), businessWithoutQuota("d"));
  for (let i = 0; i < 5; i++) await allUnknownEmpty.recovery.tick();
  assert.equal(allUnknownEmpty.stats().switches, 2); assert.equal(allUnknownEmpty.stats().sends, 0);
  assert.equal(allUnknownEmpty.recovery.getStatus().state, "waiting");
  assert.equal(allUnknownEmpty.stats().stored.excluded.c.retryAt, null);
  assert.equal(allUnknownEmpty.stats().stored.excluded.d.retryAt, null);
  allUnknownEmpty.advance(31 * 60000);
  const recoveredUnknown = createAutoRecovery(allUnknownEmpty.deps); recoveredUnknown.configure(true, NOW - 1000);
  allUnknownEmpty.bridge.readUsage = async () => ({ accountId: `workspace-${allUnknownEmpty.stats().activeId}`,
    ordinaryUsageAllowed: allUnknownEmpty.stats().activeId === "c" });
  await recoveredUnknown.tick();
  assert.equal(allUnknownEmpty.stats().activeId, "c", "previously rejected Team returns to fallback candidates after cooldown");
  assert.equal(allUnknownEmpty.stats().sends, 0);
  await recoveredUnknown.tick();
  assert.equal(allUnknownEmpty.stats().sends, 1, "Team without numeric quota can recover via verified live availability");
  const cancelFallback = fixture({ beforeSwitch: async () => cancelFallback.stats().warnings === 1 ? "elapsed" : "cancelled" });
  cancelFallback.bridge.readUsage = async () => ({ accountId: `workspace-${cancelFallback.stats().activeId}`, ordinaryUsageAllowed: false });
  for (let i = 0; i < 5; i++) await cancelFallback.recovery.tick();
  assert.equal(cancelFallback.stats().switches, 1); assert.equal(cancelFallback.stats().sends, 0);
  assert.equal(cancelFallback.stats().warnings, 2); assert.equal(cancelFallback.stats().stored.pending, null);
  const allEmpty = fixture({ usage: { ordinaryUsageAllowed: false } });
  await allEmpty.recovery.tick(); await allEmpty.recovery.tick(); await allEmpty.recovery.tick(); await allEmpty.recovery.tick();
  assert.equal(allEmpty.stats().switches, 2); assert.equal(allEmpty.stats().sends, 0); assert.equal(allEmpty.recovery.getStatus().state, "waiting");
  const raced = fixture(); await raced.recovery.tick(); raced.results.set("task", { thread: { ...failed().thread, status: { type: "active" } }, turns: [{ id: "manual-turn", status: "inProgress" }] });
  await raced.recovery.tick(); assert.equal(raced.stats().sends, 0);

  const uncertain = fixture({ sendError: true }); await uncertain.recovery.tick(); await uncertain.recovery.tick(); await uncertain.recovery.tick(); await uncertain.recovery.tick();
  assert.equal(uncertain.stats().sends, 1); assert.equal(uncertain.stats().switches, 1); assert.equal(uncertain.recovery.getStatus().state, "attention");
  assert.deepEqual(uncertain.stats().opened, [], "never navigate on an unconfirmed continuation");
  const crash = fixture(); await crash.recovery.tick();
  const resumed = createAutoRecovery(crash.deps); resumed.configure(true, NOW - 1000); await resumed.tick(); assert.equal(crash.stats().sends, 1);
  const journal = clone(crash.stats().stored); journal.pending.jobs[0].phase = "sending";
  const ambiguous = fixture({ journal }); ambiguous.setActive("b"); ambiguous.advance(61000);
  await ambiguous.recovery.tick(); await ambiguous.recovery.tick(); assert.equal(ambiguous.stats().sends, 0);

  const multiple = fixture(); multiple.results.set("second", failed("second", "second-failed"));
  for (let i = 0; i < 7; i++) await multiple.recovery.tick();
  assert.equal(multiple.stats().switches, 1); assert.equal(multiple.stats().sends, 2);
  assert.deepEqual(multiple.stats().opened, ["task"], "batch recovery opens only the first confirmed task");
  const navigationRestart = fixture();
  for (let i = 0; i < 3; i++) await navigationRestart.recovery.tick();
  const restartedNavigation = createAutoRecovery(navigationRestart.deps);
  restartedNavigation.configure(true, NOW - 1000); await restartedNavigation.tick();
  assert.deepEqual(navigationRestart.stats().opened, ["task"], "application restart must not navigate again");
  // A second quota failure moves to another account, without cycling to exhausted accounts.
  const again = fixture(); await again.recovery.tick(); await again.recovery.tick(); await again.recovery.tick(); await again.recovery.tick();
  again.results.set("task", failed("task", "new-failure")); again.advance(1000);
  await again.recovery.tick(); assert.equal(again.stats().activeId, "c");
  assert.equal(again.stats().switches, 2);

  const repeat = fixture(); repeat.accounts.push(account("d", 40));
  repeat.bridge.readUsage = async () => ({ accountId: `workspace-${repeat.stats().activeId}`,
    ordinaryUsageAllowed: repeat.stats().activeId !== "b",
    rateLimits: { primary: { usedPercent: 100, resetsAt: NOW / 1000 + 7200 } } });
  for (let i = 0; i < 5; i++) await repeat.recovery.tick();
  assert.equal(repeat.stats().activeId, "c");
  assert.equal(repeat.stats().stored.excluded.b.retryAt, NOW + 7200000);
  repeat.advance(31 * 60000);
  repeat.results.set("task", failed("task", "second-round"));
  const repeatRestart = createAutoRecovery(repeat.deps); repeatRestart.configure(true, NOW - 1000);
  await repeatRestart.tick();
  assert.equal(repeat.stats().activeId, "d", "after app restart and 31 minutes, skip the already rejected candidate");
  const legacy = fixture({ journal: { version: 1, handled: [], excluded: { b: NOW + 30 * 60000 }, pending: null } });
  await legacy.recovery.tick();
  assert.equal(legacy.stats().activeId, "c");
  assert.equal(legacy.stats().stored.version, 2);
  assert.equal(legacy.stats().stored.excluded.b.confirmedAt, NOW);
  assert.equal(legacy.stats().stored.excluded.b.retryAt, NOW + 86400000, "migrate and persist old cooldown entries on startup");

  const endpoint = process.platform === "win32" ? `\\\\.\\pipe\\codexauth-test-${process.pid}` : path.join(os.tmpdir(), `codexauth-test-${process.pid}.sock`);
  const sockets = new Set();
  const server = net.createServer((socket) => {
    sockets.add(socket); socket.on("close", () => sockets.delete(socket));
    socket.once("data", () => {
      const data = Buffer.from(JSON.stringify({ id: 1, jsonrpc: "2.0", result: { success: true, contentItems: [{ type: "inputText", text: '{"ok":true}' }] } }));
      const frame = Buffer.alloc(data.length + 4); frame.writeUInt32LE(data.length); data.copy(frame, 4);
      socket.write(frame.subarray(0, 2)); setImmediate(() => socket.end(frame.subarray(2)));
    });
  });
  await new Promise((resolve) => server.listen(endpoint, resolve));
  try { assert.deepEqual(parseToolResult(await pipeRequest(endpoint, "tools/list", {})), { ok: true }); }
  finally { for (const socket of sockets) socket.destroy(); await new Promise((resolve) => server.close(resolve)); }
  assert.throws(() => parseToolResult({ success: false, contentItems: [] }));
  await assert.rejects(pipeRequest(endpoint, "tools/list", {}, 1000), (error) => error.code === "CODEX_PIPE_CONNECTION");
  const requiredTools = ["read_thread", "list_threads", "send_message_to_thread", "get_usage_limits"]
    .map((name) => ({ name, namespace: "codex_app" }));
  const pipeNames = ["codex-browser-use-00000000-0000-0000-0000-000000000001", "codex-browser-use-00000000-0000-0000-0000-000000000002"];
  const appToolsPipe = "codex-app-tools-00000000-0000-0000-0000-000000000003";
  const pipePath = (name) => `\\\\.\\pipe\\${name}`;
  for (const name of [appToolsPipe, pipeNames[0]]) {
    for (const fromEnvironment of [false, true]) {
      const probes = [];
      const discovery = createDesktopBridge({ platform: "win32",
        env: fromEnvironment ? { CODEX_APP_TOOLS_PIPE_PATH: pipePath(name) } : {},
        listPipes: async () => fromEnvironment ? [] : [name],
        request: async (pipe, method) => {
          probes.push(pipe); assert.equal(method, "tools/list");
          return { tools: requiredTools };
        } });
      assert.equal(await discovery.discover(), pipePath(name), "discover new and legacy app-tools endpoints through environment or enumeration");
      assert.deepEqual(probes, [pipePath(name)]);
    }
  }
  const discoveryProbes = [];
  const separatedServices = createDesktopBridge({ platform: "win32",
    env: { CODEX_APP_TOOLS_PIPE_PATH: pipePath(appToolsPipe) },
    listPipes: async () => [appToolsPipe, pipeNames[0], "codex-app-tools-invalid", "unrelated-service"],
    request: async (pipe) => {
      discoveryProbes.push(pipe);
      return { tools: pipe === pipePath(appToolsPipe) ? requiredTools : [{ name: "browser", namespace: "browser" }] };
    } });
  assert.equal(await separatedServices.discover(), pipePath(appToolsPipe), "browser-only service must not obscure the app-tools endpoint");
  assert.deepEqual(discoveryProbes.sort(), [pipePath(appToolsPipe), pipePath(pipeNames[0])].sort(), "deduplicate endpoints and ignore unrelated pipe names");
  const ambiguousServices = createDesktopBridge({ platform: "win32", env: {},
    listPipes: async () => [appToolsPipe, pipeNames[0]], request: async () => ({ tools: requiredTools }) });
  await assert.rejects(ambiguousServices.discover(), /多个 Codex 桌面实例/, "never choose between two compatible desktop endpoints");
  const untrustedEnvironment = createDesktopBridge({ platform: "win32",
    env: { CODEX_APP_TOOLS_PIPE_PATH: "\\\\remote\\pipe\\" + appToolsPipe }, listPipes: async () => [],
    request: async () => { assert.fail("only known local pipe names can be probed"); } });
  await assert.rejects(untrustedEnvironment.discover(), /未连接到兼容/);
  let discoveryAttempts = 0, usageCalls = 0;
  const slowDiscovery = createDesktopBridge({ platform: "win32", env: {}, listPipes: async () => [appToolsPipe],
    request: async (_pipe, method, _params, timeoutMs) => {
      if (method === "tools/list") {
        assert.equal(timeoutMs, 4000);
        if (++discoveryAttempts === 1) throw Object.assign(new Error("busy"), { code: "CODEX_PIPE_TIMEOUT" });
        return { tools: requiredTools };
      }
      usageCalls++;
      return { success: true, contentItems: [{ type: "inputText", text: '{"ordinaryUsageAllowed":true}' }] };
    } });
  assert.equal((await slowDiscovery.readUsage("anchor")).ordinaryUsageAllowed, true);
  assert.equal(discoveryAttempts, 2, "read-only calls retry failed endpoint discovery");
  assert.equal(usageCalls, 1);
  const statusCalls = [];
  let statusMode = "idle", legacyCursor = false, legacyReadFails = false;
  const statusBridge = createDesktopBridge({ platform: "win32", env: {}, listPipes: async () => [appToolsPipe],
    request: async (_pipe, method, params) => {
      if (method === "tools/list") return { tools: [...requiredTools, { name: "wait_threads", namespace: "codex_app" }] };
      statusCalls.push(params);
      assert.equal(params.tool, "read_thread", "wait_threads aborts when the calling turn has already failed");
      assert.equal(params.threadId, "anchor");
      const { threadId: id, cursor } = params.arguments;
      if (cursor) {
        assert.deepEqual(JSON.parse(cursor), { requestedThreadId: id, rolloutOrdinal: 1, includeAnchor: false, scope: { kind: "turns" } });
        if (legacyCursor) return { success: false, contentItems: [{ type: "inputText", text: `Unknown cursor for thread ${id}` }] };
      } else {
        assert.equal(legacyCursor, true, "modern status checks never materialize oversized history");
        if (legacyReadFails) return { success: false };
      }
      if (statusMode === "error") return { success: false };
      const result = { thread: { id, kind: "codex", hostId: "local", status: { type: statusMode } }, turns: [] };
      if (statusMode === "missing") delete result.thread;
      if (statusMode === "wrong-host") result.thread.hostId = "remote";
      if (statusMode === "wrong-id") result.thread.id = "another-thread";
      if (statusMode === "wrong-kind") result.thread.kind = "chatgpt";
      if (statusMode === "missing-turns") delete result.turns;
      return { success: true, contentItems: [{ type: "inputText", text: JSON.stringify(result) }] };
    } });
  const oldIds = Array.from({ length: 9 }, (_, i) => "old-" + i);
  assert.equal((await statusBridge.readThreadStatuses(oldIds, "anchor")).length, 9);
  assert.equal(statusCalls.length, 9, "one history-free native read per target, without a running caller");
  statusMode = "active";
  assert.equal((await statusBridge.readThreadStatuses(["old-0"], "anchor"))[0].thread.status.type, "active");
  for (statusMode of ["missing", "error", "wrong-host", "wrong-id", "wrong-kind", "missing-turns", "unknown"]) {
    await assert.rejects(statusBridge.readThreadStatuses(["old-0"], "anchor"), /状态/);
  }
  statusMode = "idle";
  const endedCaller = fixture();
  endedCaller.deps.getAnchor = async () => "anchor";
  endedCaller.deps.getLocalThreads = async () => [{ id: "task", updatedAt: NOW / 1000 }, ...oldIds.map(id => ({ id, updatedAt: NOW / 1000 - 600 }))];
  endedCaller.bridge.readThreadStatuses = statusBridge.readThreadStatuses;
  await endedCaller.recovery.tick();
  assert.equal(endedCaller.stats().warnings, 1, "a quota-failed caller with oversized hidden history reaches countdown");
  assert.equal(endedCaller.stats().switches, 1);
  legacyCursor = true;
  assert.equal((await statusBridge.readThreadStatuses(["old-0"], "anchor"))[0].thread.id, "old-0", "older desktops keep the conservative history-based check");
  legacyReadFails = true;
  await assert.rejects(statusBridge.readThreadStatuses(["old-0"], "anchor"), /状态/, "a failed fallback never certifies idle");
  const beforeCancelled = statusCalls.length;
  assert.deepEqual(await statusBridge.readThreadStatuses(oldIds, "anchor", () => false), []);
  assert.equal(statusCalls.length, beforeCancelled, "cancellation prevents further state reads");

  function connectionFixture({ failures = 1, protocolFailure = false } = {}) {
    let calls = 0, enumerations = 0;
    const used = [];
    const bridge = createDesktopBridge({ platform: "win32", env: {},
      listPipes: async () => [enumerations++ === 0 ? pipeNames[0] : appToolsPipe],
      request: async (pipe, method, params) => {
        if (method === "tools/list") return { tools: requiredTools };
        assert.equal(params.callerSource, "codex", "desktop 26.924 requires the caller source on every tool call");
        calls++; used.push(pipe);
        if (protocolFailure) return { success: false };
        if (calls <= failures) throw Object.assign(new Error("disconnected"), { code: "CODEX_PIPE_CLOSED" });
        return { success: true, contentItems: [{ type: "inputText", text: '{"threads":[]}' }] };
      },
    });
    return { bridge, stats: () => ({ calls, enumerations, used }) };
  }
  const transportReconnect = connectionFixture();
  assert.deepEqual(await transportReconnect.bridge.listThreads("task"), { threads: [] });
  assert.equal(transportReconnect.stats().calls, 2);
  assert.equal(transportReconnect.stats().enumerations, 2);
  assert.notEqual(...transportReconnect.stats().used, "read reconnect discovers the replacement pipe");
  assert.equal(transportReconnect.stats().used[1], pipePath(appToolsPipe), "reconnect supports migration to the dedicated app-tools endpoint");
  const repeatedFailure = connectionFixture({ failures: 3 });
  await assert.rejects(repeatedFailure.bridge.readUsage("task"));
  assert.equal(repeatedFailure.stats().calls, 2, "reconnect attempts are bounded");
  const uncertainSend = connectionFixture();
  await assert.rejects(uncertainSend.bridge.continueThread("task", "continue"));
  assert.equal(uncertainSend.stats().calls, 1, "never replay a continuation after a lost response");
  const uncertainNavigation = connectionFixture();
  await assert.rejects(uncertainNavigation.bridge.openThread("task"));
  assert.equal(uncertainNavigation.stats().calls, 1, "navigation is not retried after a lost response");
  const navigationRequests = [];
  const navigationBridge = createDesktopBridge({ platform: "win32", env: {}, listPipes: async () => [pipeNames[0]],
    request: async (_pipe, method, params) => {
      if (method === "tools/list") return { tools: requiredTools };
      navigationRequests.push(params);
      return { success: true, contentItems: [{ type: "inputText", text: '{"ok":true}' }] };
    } });
  await navigationBridge.openThread("original-task");
  assert.equal(navigationRequests[0].tool, "navigate_to_codex_page");
  assert.deepEqual(navigationRequests[0].arguments, { threadId: "original-task" });
  const incompatible = connectionFixture({ protocolFailure: true });
  await assert.rejects(incompatible.bridge.listThreads("task"));
  assert.equal(incompatible.stats().calls, 1, "protocol errors are not connection retries");
  console.log("Auto recovery validation passed: persisted exhaustion, reset boundaries, legacy migration, fresh-quota release, restart, ranking, countdown cancellation, idle guard, batch resume and desktop transport.");
}
run().catch((error) => { console.error(error); process.exitCode = 1; });
