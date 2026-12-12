const { canResetAccount } = require("../quota/reset-credits");
const { rankAccounts, accountPriority } = require("./ranking");
const { canRestart, localThreads, matchesJob, isQuotaFailure, isAuthRevocationFailure } = require("./jobs");

function createPreflight({ deps, now, setStatus, recordMacEvent, dismissJobs, getJournal }) {
  let warningAbort = null;
  async function checkedCandidate(accounts, activeId, allowed) {
    const checked = new Map(accounts.map((account) => [account.id, account]));
    for (const { account } of rankAccounts(accounts, activeId, getJournal().excluded, now())) {
      if (!allowed()) return null;
      setStatus("checking", "正在查询备用账号的在线额度，确认后才会切换。" );
      const result = await deps.checkCandidate?.(account.id, allowed);
      if (!allowed()) return null;
      if (result?.quota) checked.set(account.id, { ...account, quotaSnapshot: result.quota });
      if (result?.available === true) return account;
    }
    if (deps.resetEnabled?.()) {
      if ([...checked.values()].some((account) => account.autoResetAttempt && !["verified", "not-sent"].includes(account.autoResetAttempt.status))) {
        setStatus("attention", "上次用卡结果尚未确认，已暂停自动用卡；请在 Codex 用量页检查并刷新该账号额度。" );
        return null;
      }
      const backups = [...checked.values()].filter((account) => account.id !== activeId && canResetAccount(account, account.quotaSnapshot, now()))
        .sort((a, b) => accountPriority(a) - accountPriority(b) || a.id.localeCompare(b.id));
      const resetCandidates = [];
      for (const account of backups) {
        if (!allowed() || !deps.resetEnabled()) return null;
        const result = await deps.readResetCandidate?.(account.id, allowed);
        if (!allowed()) return null;
        if (result?.available === true) return account;
        const credit = result?.resetCredit;
        if (result?.available === false && canResetAccount(account, result.quota, now())
          && typeof credit?.id === "string" && credit.id && (credit.expiresAt === null || Number.isFinite(credit.expiresAt))) {
          resetCandidates.push({ ...account, quotaSnapshot: result.quota, needsReset: true, resetCredit: credit });
        }
      }
      const eligible = resetCandidates.filter((account) => account.resetCredit.expiresAt === null || account.resetCredit.expiresAt > now());
      eligible.sort((a, b) => accountPriority(a) - accountPriority(b)
        || (a.resetCredit.expiresAt ?? Infinity) - (b.resetCredit.expiresAt ?? Infinity) || a.id.localeCompare(b.id));
      if (eligible.length) return eligible[0];
    }
    setStatus("waiting", "备用账号在线额度不足、未知或查询失败，稍后重试。" );
    return null;
  }
  async function approveSwitch(target, sourceId, jobs, anchor, allowed, cutoff = 0) {
    if (!allowed()) return null;
    if (deps.bridge.historyCaughtUp && !deps.bridge.historyCaughtUp()) {
      await recordMacEvent("history-not-synced", jobs[0]);
      setStatus("waiting", "部分本地任务记录尚未同步，稍后重新检查。");
      return null;
    }
    const abort = new AbortController();
    warningAbort = abort;
    setStatus("countdown", "自动切换倒计时中，可在浮窗弹窗中取消本次。" );
    let decision;
    const isAuthRevoked = jobs.some((job) => job.authRevoked === true);
    try {
      decision = await deps.beforeSwitch({ targetLabel: (target.displayName || target.identity?.email || "候选账号")
        + (target.needsReset ? "（将使用 1 张重置卡）" : ""),
        taskCount: jobs.filter(job => !job.switchOnly).length, usesReset: target.needsReset === true,
        authRevoked: isAuthRevoked }, abort.signal);
    } finally {
      if (warningAbort === abort) warningAbort = null;
    }
    if (!allowed()) return null;
    await recordMacEvent(decision === "elapsed" ? "countdown-elapsed" : decision === "cancelled" ? "countdown-cancelled" : "countdown-unavailable", jobs[0]);
    if (!allowed()) return null;
    if (decision !== "elapsed") {
      await dismissJobs(jobs, decision === "cancelled" ? "cancelled" : "attention", decision === "cancelled"
        ? "已取消本次自动切换；这次中断不会再次自动重试，新中断仍会监听。"
        : "切换提醒未能完整显示，已取消本次自动切换，请手动继续任务。");
      return null;
    }
    // The user may have resumed a task or changed an account during the warning.
    const freshAccounts = await deps.getAccounts();
    if (!allowed()) return null;
    if (freshAccounts.activeAccountId !== sourceId) {
      await dismissJobs(jobs, "cancelled", "账号已被手动切换，已取消本次自动恢复。");
      return null;
    }
    const stillEligible = target.needsReset
      ? deps.resetEnabled?.() && canResetAccount(freshAccounts.accounts.find((account) => account.id === target.id), undefined, now())
      : rankAccounts(freshAccounts.accounts, sourceId, getJournal().excluded, now()).some((item) => item.account.id === target.id);
    if (!stillEligible) {
      setStatus("waiting", "候选账号状态已改变，稍后重新选择账号并倒计时。");
      return null;
    }
    // Query before the final idle/task checks: work may start while HTTP waits.
    const quota = target.needsReset ? null : await deps.checkCandidate?.(target.id, allowed, true);
    if (!allowed()) return null;
    if (!target.needsReset && quota?.available !== true) {
      setStatus("waiting", "候选账号在线额度不足或尚未确认，保留当前账号并稍后重试。" );
      return null;
    }
    if (!await desktopIsIdle(anchor, allowed)) return null;
    const freshJobs = [];
    for (const job of jobs) {
      const result = await deps.bridge.readThread(job.threadId);
      if (!allowed()) return null;
      if (matchesJob(result, job, cutoff)) freshJobs.push(job);
      else job.phase = "skipped";
    }
    if (!freshJobs.length) {
      await dismissJobs(jobs, "cancelled", "原任务状态已改变，已取消本次自动切换。");
      return null;
    }
    if (target.needsReset) {
      const stillNeeded = async () => {
        if (!allowed() || !deps.resetEnabled?.()) return false;
        const current = await deps.getAccounts();
        if (!allowed() || current.activeAccountId !== sourceId || !await desktopIsIdle(anchor, allowed)) return false;
        let matching = false;
        for (const job of freshJobs) {
          const result = await deps.bridge.readThread(job.threadId);
          if (!allowed()) return false;
          if (matchesJob(result, job, cutoff)) matching = true;
          else job.phase = "skipped";
        }
        return matching;
      };
      setStatus("checking", "正在核验并使用一张重置卡，随后重新确认额度。" );
      const reset = await deps.resetCandidate?.(target.id, sourceId, allowed, stillNeeded, target.resetCredit);
      if (!allowed()) return null;
      if (reset?.available !== true) {
        setStatus("attention", reset?.reason || "重置后的额度未确认，未切换账号，也不会连续使用下一张卡。" );
        return null;
      }
      if (!await stillNeeded()) return null;
      delete getJournal().excluded[target.id];
      return freshJobs.filter((job) => job.phase !== "skipped");
    }
    return freshJobs;
  }
  async function desktopIsIdle(anchor, allowed) {
    const list = await deps.bridge.listThreads(anchor);
    if (!allowed()) return false;
    const metadata = deps.getLocalThreads ? await deps.getLocalThreads() : null;
    if (!allowed()) return false;
    if (!canRestart({ ...list, localCoverageComplete: metadata !== null || list.localCoverageComplete === true })) {
      setStatus("waiting", "仍有其他本地任务在运行，暂缓切换账号。" ); return false;
    }
    // Active goals can be idle briefly between their automatically scheduled
    // turns. Treat them as running unless their latest turn exhausted quota.
    for (const goal of await deps.bridge.listGoals?.() ?? []) {
      if (goal.status !== "active") continue;
      const result = await deps.bridge.readThread(goal.threadId);
      if (!allowed()) return false;
      if (!isQuotaFailure(result) && !isAuthRevocationFailure(result)) {
        setStatus("waiting", "仍有其他目标在运行，暂缓切换账号。" ); return false;
      }
    }
    if (metadata) {
      setStatus("checking", "正在检查其他本地任务是否已结束。" );
      const visible = new Set(localThreads(list).map((thread) => thread.id));
      const others = metadata.filter((thread) => !visible.has(thread.id));
      if (deps.bridge.readThreadStatuses && others.length) {
        const results = await deps.bridge.readThreadStatuses(others.map((thread) => thread.id), anchor, allowed);
        if (!allowed()) return false;
        if (results.length !== others.length || results.some((result) => !result?.thread
          || !["idle", "notLoaded", "systemError"].includes(result.thread.status?.type)
          || ["inProgress", "running"].includes(result.turns?.[0]?.status))) {
          setStatus("waiting", "仍有其他本地任务在运行或状态未确认，暂缓切换账号。" ); return false;
        }
        return true;
      }
      for (let i = 0; i < others.length; i += 4) {
        const results = await Promise.all(others.slice(i, i + 4).map((thread) => deps.bridge.readThread(thread.id)));
        if (!allowed()) return false;
        if (results.some((result) => !result?.thread || result.thread.status?.type === "active")) {
          setStatus("waiting", "仍有其他本地任务在运行，暂缓切换账号。" ); return false;
        }
      }
    }
    return true;
  }
  // Called inside the account-operation lock, after online checks and just
  // before terminating the selected Mac process. Re-read the original turn.
  const stillNeedsSwitch = (jobs, anchor, allowed) => async () => {
    if (!allowed() || !await desktopIsIdle(anchor, allowed)) return false;
    for (const job of jobs) {
      if (!matchesJob(await deps.bridge.readThread(job.threadId), job)) return false;
    }
    return allowed();
  };

  return { checkedCandidate, approveSwitch, desktopIsIdle, stillNeedsSwitch, cancel: () => warningAbort?.abort() };
}

module.exports = { createPreflight };
