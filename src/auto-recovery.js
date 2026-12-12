const { rankAccounts, quotaExclusion, isAccountExcluded } = require("./recovery/ranking");
const { jobKey, canRestart, matchesJob, recoveryJob, isQuotaFailure, isAuthRevocationFailure,
  CONTINUE_PROMPT, AUTH_REVOKED_CONTINUE_PROMPT } = require("./recovery/jobs");
const { scanThreads } = require("./recovery/scan");
const { createPreflight } = require("./recovery/preflight");
const { resumePending } = require("./recovery/resume");

const POLL_MS = 3000;
function createAutoRecovery(deps) {
  const now = deps.now ?? Date.now;
  let enabled = false, since = 0, generation = 0, busy = false, journal = null, scanFailed = false;
  let status = { state: "disabled", message: "未开启自动切换与续任务。" };
  const cache = new Map();
  const setStatus = (state, message) => {
    if (status.state === state && status.message === message) return;
    status = { state, message, updatedAt: new Date(now()).toISOString() };
    deps.onStatus?.(status);
  };
  let sourceRetry = null;
  let saveQueue = Promise.resolve();
  const save = () => {
    const snapshot = JSON.parse(JSON.stringify(journal));
    saveQueue = saveQueue.catch(() => {}).then(() => deps.saveJournal(snapshot));
    return saveQueue;
  };
  // Store reason codes only. Duplicate polls must not grow the journal.
  async function recordMacEvent(reason, job) {
    if (!deps.bridge.historyCaughtUp || !job || !journal) return;
    const events = journal.events ?? [];
    const last = events.at(-1);
    if (last?.reason === reason && last.threadId === job.threadId && last.turnId === job.turnId) return;
    journal.events = [...events.slice(-31), { at: now(), reason, threadId: job.threadId, turnId: job.turnId }];
    await save();
  }
  const failure = (message) => setStatus("attention", message);
  async function dismissJobs(jobs, state, message) {
    journal.handled = [...new Set([...journal.handled, ...jobs.map(jobKey)])].slice(-1000);
    journal.pending = null;
    await save();
    setStatus(state, message);
  }

  const preflight = createPreflight({ deps, now, setStatus, recordMacEvent, dismissJobs, getJournal: () => journal });
  const { checkedCandidate, approveSwitch, desktopIsIdle, stillNeedsSwitch } = preflight;

  function configure(nextEnabled, nextSince) {
    const next = nextEnabled === true;
    if (enabled === next && since === nextSince) return;
    sourceRetry = null;
    enabled = next; since = Number(nextSince) || now(); generation += 1;
    scanFailed = false;
    preflight.cancel();
    cache.clear();
    setStatus(enabled ? "watching" : "disabled", enabled ? "正在监听额度耗尽的任务。" : "未开启自动切换与续任务。" );
  }
  function invalidate() {
    sourceRetry = null;
    generation += 1;
    preflight.cancel();
    cache.clear();
    // Also retire a batch when a manual action arrives between polling ticks.
    if (journal?.pending) {
      journal.pending = null;
    }
    if (enabled) setStatus("cancelled", "登录操作已改变，已取消待恢复任务。");
    const persisted = journal ? save() : Promise.resolve();
    persisted.catch(() => failure("无法保存恢复取消状态，请关闭自动恢复并检查磁盘。"));
    return persisted;
  }
  async function tick() {
    if (busy || deps.isPaused?.()) return;
    busy = true;
    const revision = generation;
    const allowed = () => enabled && revision === generation;
    try {
      if (!journal) {
        journal = await deps.loadJournal() ?? { version: 2, handled: [], excluded: {}, pending: null };
        if (![1, 2].includes(journal.version) || !Array.isArray(journal.handled) || !journal.excluded || typeof journal.excluded !== "object") {
          throw new Error("自动恢复记录格式异常，请检查本地 auto-recovery.json。" );
        }
      }
      if (!allowed()) {
        if (journal.pending) { journal.pending = null; await save(); }
        return;
      }
      const accounts = await deps.getAccounts();
      if (!allowed()) return;
      if (!accounts.activeAccountId) { failure("请先导入当前 Codex 登录账号。" ); return; }
      let migrated = journal.version === 1;
      journal.version = 2;
      for (const account of accounts.accounts) {
        if (typeof journal.excluded[account.id] !== "number") continue;
        journal.excluded[account.id] = quotaExclusion(account, null, journal.excluded[account.id] - 30 * 60 * 1000);
        migrated = true;
      }
      if (migrated) { await save(); if (!allowed()) return; }
      if (journal.pending) {
        await resumePending({ deps, accounts, journal, since, allowed, now, save, setStatus, failure, preflight });
        return;
      }
      const anchor = await deps.getAnchor();
      if (!anchor || !allowed()) return;
      const cutoff = Math.max(since, accounts.activeSince || 0);
      const scan = await scanThreads({ deps, cutoff, anchor, allowed, cache, now, handled: new Set(journal.handled) });
      if (!scan || !allowed()) return;
      const { list, metadata, failures } = scan;
      const recoveredScan = scanFailed;
      scanFailed = false;
      if (!failures.length) {
        if (status.state === "waiting" || recoveredScan) setStatus("watching", "正在监听额度耗尽的任务。" );
        return;
      }
      const isAuthRevokedBatch = failures.some((job) => job.authRevoked === true);
      if (!canRestart({ ...list, localCoverageComplete: metadata !== null || list.localCoverageComplete === true })) {
        await recordMacEvent("work-busy-or-unknown", failures[0]);
        setStatus("waiting", isAuthRevokedBatch
          ? "检测到账号登录失效；等待其他任务结束后再切换，避免重启打断它们。"
          : "检测到额度中断；等待其他任务结束后再切换，避免重启打断它们。" ); return;
      }
      if (deps.requireSourceLimit) {
        const sourceKey = `${accounts.activeAccountId}:${jobKey(failures[0])}`;
        if (sourceRetry?.key === sourceKey && now() < sourceRetry.after) return;
        if (isAuthRevokedBatch) {
          if (deps.verifySourceRevoked) {
            const confirmed = await deps.runAccountOperation(() => deps.verifySourceRevoked(accounts.activeAccountId, anchor)).catch(() => false);
            if (!allowed()) return;
            if (confirmed !== true) {
              sourceRetry = { key: sourceKey, after: now() + 60000 };
              await recordMacEvent("source-revocation-unconfirmed", failures[0]);
              setStatus("waiting", "当前账号登录失效状态尚未确认，已暂缓切换。");
              return;
            }
          }
          sourceRetry = null;
        } else {
          const source = accounts.accounts.find(account => account.id === accounts.activeAccountId);
          const live = await deps.runAccountOperation(() => deps.bridge.readUsage(anchor)).catch(() => null);
          if (!allowed()) return;
          if (!source?.identity?.userId || live?.accountId !== source.identity.userId || live.ordinaryUsageAllowed !== false
            || (failures[0].switchOnly && live.exhausted !== true)) {
            sourceRetry = { key: sourceKey, after: now() + 60000 };
            await recordMacEvent("source-quota-unconfirmed", failures[0]);
            setStatus("waiting", "当前账号的在线额度尚未确认耗尽，已暂缓切换。");
            return;
          }
          sourceRetry = null;
        }
      }
      const target = await checkedCandidate(accounts.accounts, accounts.activeAccountId, allowed);
      if (!target || !allowed()) {
        if (!target && allowed()) await recordMacEvent("no-confirmed-backup", failures[0]);
        return;
      }
      // Recheck immediately before changing global authentication/restarting the app.
      if (!await desktopIsIdle(anchor, allowed)) return;
      const freshFailures = [];
      for (const job of failures) {
        const result = await deps.bridge.readThread(job.threadId);
        if (!allowed()) return;
        if (matchesJob(result, job, cutoff)) freshFailures.push(job);
      }
      if (!freshFailures.length) return;
      const approvedJobs = await approveSwitch(target, accounts.activeAccountId, freshFailures, anchor, allowed, cutoff);
      if (!approvedJobs || !allowed()) return;
      const approvedAuthRevoked = approvedJobs.some((job) => job.authRevoked === true);
      let sourceUsage = null;
      if (approvedAuthRevoked) {
        if (deps.requireSourceLimit && deps.verifySourceRevoked) {
          const stillRevoked = await deps.runAccountOperation(async () => {
            const fresh = await deps.getAccounts();
            if (!allowed() || fresh.activeAccountId !== accounts.activeAccountId) return false;
            try { return await deps.verifySourceRevoked(accounts.activeAccountId, anchor); }
            catch { return false; }
          });
          if (!allowed()) return;
          if (stillRevoked !== true) {
            setStatus("waiting", "当前账号登录失效状态尚未确认，已暂缓切换。");
            return;
          }
        }
      } else {
        sourceUsage = await deps.runAccountOperation(async () => {
          const fresh = await deps.getAccounts();
          if (!allowed() || fresh.activeAccountId !== accounts.activeAccountId) return null;
          try { return await deps.bridge.readUsage(anchor); }
          catch { return null; } // A native quota failure remains evidence if this read is unavailable.
        });
        if (!allowed()) return;
        if (deps.requireSourceLimit && (sourceUsage?.ordinaryUsageAllowed !== false ||
          (approvedJobs[0].switchOnly && sourceUsage.exhausted !== true) ||
          sourceUsage.accountId !== accounts.accounts.find(a => a.id === accounts.activeAccountId)?.identity?.userId)) {
          setStatus("waiting", "当前账号的在线额度尚未确认耗尽，已暂缓切换。");
          return;
        }
      }
      if (approvedAuthRevoked && deps.markSourceRevoked) {
        await deps.markSourceRevoked(accounts.activeAccountId).catch(() => {});
        if (!allowed()) return;
      }
      journal.pending = { stage: "switching", enabledAt: since, sourceId: accounts.activeAccountId,
        targetId: target.id, createdAt: now(), jobs: approvedJobs };
      journal.handled = [...journal.handled, ...approvedJobs.map(jobKey)].slice(-1000);
      const source = accounts.accounts.find((account) => account.id === accounts.activeAccountId);
      journal.excluded = Object.fromEntries(accounts.accounts.filter((account) =>
        isAccountExcluded(account, journal.excluded[account.id], now())).map((account) => [account.id, journal.excluded[account.id]]));
      if (approvedAuthRevoked) {
        if (!deps.markSourceRevoked) {
          journal.excluded[accounts.activeAccountId] = { confirmedAt: now(), retryAt: null };
        }
      } else {
        journal.excluded[accounts.activeAccountId] = quotaExclusion(source, sourceUsage, now());
      }
      await save();
      if (!allowed()) return;
      setStatus("switching", "正在切换候选账号并重启 Codex，随后核验实际额度。" );
      await deps.switchAccount(target.id, accounts.activeAccountId, allowed, stillNeedsSwitch(approvedJobs, anchor, allowed), approvedJobs[0].threadId);
      deps.bridge.reset();
      if (!allowed() || !journal.pending) return;
      journal.pending.stage = "switched";
      await save();
      if (allowed()) setStatus("resuming", "账号已切换，等待 Codex 就绪后继续原任务。" );
    } catch (error) {
      if (allowed()) {
        if (journal?.pending?.stage === "switching") {
          await recordMacEvent(error.reason === "history-not-synced" ? error.reason
            : error.code === "ONLINE_PREFLIGHT" ? "switch-preflight-deferred" : "switch-unconfirmed", journal.pending.jobs[0]);
        }
        if (error.code === "ONLINE_PREFLIGHT" && journal?.pending?.stage === "switching") {
          const jobs = new Set(journal.pending.jobs.map(jobKey));
          journal.handled = journal.handled.filter((item) => !jobs.has(item));
          journal.pending = null;
          await save();
        } else if (journal?.pending?.stage === "switched") {
          if (now() - journal.pending.createdAt > 120000) {
            journal.pending = null;
          } else {
            const retries = (Number(journal.pending.retryCount) || 0) + 1;
            journal.pending.retryCount = retries;
            journal.pending.nextAttemptAt = now() + Math.min(30000, 5000 * retries);
          }
          await save();
        }
        scanFailed = !journal?.pending;
        failure(error.message || "自动恢复失败，请检查 Codex 状态。" );
      }
    } finally {
      // Disabling during any asynchronous step cancels all subsequent work.
      if ((!enabled || revision !== generation) && journal?.pending) { journal.pending = null; await save().catch(() => {}); }
      busy = false;
    }
  }
  return { configure, invalidate, tick, getStatus: () => ({ ...status }) };
}

module.exports = { createAutoRecovery, rankAccounts, isQuotaFailure, isAuthRevocationFailure, recoveryJob, canRestart, quotaExclusion, isAccountExcluded, POLL_MS, CONTINUE_PROMPT, AUTH_REVOKED_CONTINUE_PROMPT };
