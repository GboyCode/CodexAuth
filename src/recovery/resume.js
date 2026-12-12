const { sameGoal } = require("../codex-goals");
const { quotaExclusion } = require("./ranking");
const { matchesJob, continuationPrompt } = require("./jobs");

async function resumePending({ deps, accounts, journal, since, allowed, now, save, setStatus, failure, preflight }) {
  const { checkedCandidate, approveSwitch, desktopIsIdle, stillNeedsSwitch } = preflight;
  const pending = journal.pending;
  if (pending.enabledAt !== since) { journal.pending = null; await save(); return; }
  if (pending.stage === "switching") {
    failure("上次切换过程被中断，请确认 Codex 登录状态并手动继续任务。" );
    journal.pending = null; await save(); return;
  }
  if (accounts.activeAccountId !== pending.targetId) {
    failure("账号已被手动切换，已取消待恢复任务。" );
    journal.pending = null; await save(); return;
  }
  if (pending.nextAttemptAt > now()) return;
  const job = pending.jobs.find((item) => !["done", "skipped", "uncertain"].includes(item.phase));
  if (!job) {
    const done = pending.jobs.filter((item) => item.phase === "done").length;
    const uncertain = pending.jobs.some((item) => item.phase === "uncertain");
    const navigationNote = pending.navigationFailed ? " 页面未能自动打开，可在 Codex 中选择原任务。" : "";
    journal.pending = null; await save();
    setStatus(uncertain ? "attention" : "resumed", uncertain
      ? `已确认恢复 ${done} 个任务；部分任务或目标恢复未确认，请在 Codex 中检查，未重复发送。`
      : `已切换账号并确认恢复 ${done} 个任务。${navigationNote}`);
    return;
  }
  if (job.switchOnly) {
    const target = accounts.accounts.find(a => a.id === pending.targetId);
    const live = await deps.bridge.readUsage(job.threadId);
    if (!allowed()) return;
    if (!target?.identity?.userId || live?.accountId !== target.identity.userId || live.ordinaryUsageAllowed !== true) {
      failure("切换后尚未确认新账号可用，已暂停续任务，请在 Codex 中检查登录与额度。");
      if (now() - pending.createdAt > 120000) { journal.pending = null; await save(); }
      else { pending.nextAttemptAt = now() + 15000; await save(); }
      return;
    }
    journal.pending = null; await save();
    if (!allowed()) return;
    try {
      await deps.bridge.openThread(job.threadId);
      setStatus("resumed", "已切换账号并打开已完成的原对话。");
    } catch { failure("已切换账号，请在 Codex 中打开原对话。"); }
    return;
  }
  const result = await deps.bridge.readThread(job.threadId);
  if (!allowed()) return;
  const turn = result?.turns?.[0];
  if ((turn?.id ?? null) !== job.turnId) {
    job.phase = ["sending", "sent"].includes(job.phase) && turn?.id ? "done" : "skipped";
    if (job.phase === "done" && deps.bridge.confirmContinuation
      && !await deps.bridge.confirmContinuation(job.threadId, turn.id, continuationPrompt(job))) job.phase = "uncertain";
    if (job.phase === "done" && job.goal && (!sameGoal(result.goal, job.goal)
      || !["active", "complete"].includes(result.goal.status))) job.phase = "uncertain";
    // Persist the attempt first: a restart must not keep stealing focus.
    // Navigation is optional and independent from sending a continuation.
    const shouldOpen = job.phase === "done" && !pending.navigationAttempted && typeof deps.bridge.openThread === "function";
    if (shouldOpen) pending.navigationAttempted = true;
    await save();
    if (shouldOpen && allowed()) {
      try { await deps.bridge.openThread(job.threadId); }
      catch { pending.navigationFailed = true; await save(); }
    }
    return;
  }
  if (["sending", "sent"].includes(job.phase)) {
    if (now() - job.sentAt < 60000) return;
    job.phase = "uncertain"; await save(); return;
  }
  if (!matchesJob(result, job)) { job.phase = "skipped"; await save(); return; }
  const target = accounts.accounts.find((item) => item.id === pending.targetId);
  const accountAllowed = async () => {
    if (!allowed()) return false;
    const fresh = await deps.getAccounts();
    return allowed() && fresh.activeAccountId === pending.targetId
      && (fresh.activeSince ?? 0) === (accounts.activeSince ?? 0);
  };
  const assertAccount = async () => {
    if (!await accountAllowed()) {
      journal.pending = null;
      await save();
      throw new Error("账号已改变，已停止自动恢复，请手动检查原任务。");
    }
  };
  // The same queue owns manual login mutations and this complete
  // validation-to-dispatch interval, including the goal helper lifetime.
  const usage = await deps.runAccountOperation(async () => {
    await assertAccount();
    const checked = await deps.bridge.readUsage(job.threadId);
    await assertAccount();
    if (!target?.identity?.userId || checked?.accountId !== target.identity.userId || checked.ordinaryUsageAllowed !== true) return checked;
    delete journal.excluded[target.id];
    job.phase = "sending"; job.sentAt = now(); await save();
    try {
      await assertAccount();
      if (job.goal?.status === "usageLimited") await deps.bridge.resumeGoal(job.threadId, job.goal, accountAllowed);
      await assertAccount();
      await deps.bridge.continueThread(job.threadId, continuationPrompt(job), assertAccount, job.turnId);
      job.phase = "sent";
      if (deps.bridge.navigateAfterQueue && !pending.navigationAttempted && allowed()) {
        pending.navigationAttempted = true;
        await save();
        try { await deps.bridge.openThread(job.threadId); }
        catch { pending.navigationAttempted = false; }
      }
    } catch {
      job.phase = "uncertain";
    }
    await save();
    return checked;
  });
  if (!allowed()) return;
  if (target?.identity?.userId && usage?.accountId === target.identity.userId && usage.ordinaryUsageAllowed === false) {
    journal.excluded[target.id] = quotaExclusion(target, usage, now());
    const next = await checkedCandidate(accounts.accounts, target.id, allowed);
    if (!next) {
      pending.nextAttemptAt = now() + 60000;
      await save();
      setStatus("waiting", "备用账号的实际额度仍不可用，等待账号额度恢复后重试。" ); return;
    }
    await save();
    if (!await desktopIsIdle(job.threadId, allowed)) return;
    if (!await approveSwitch(next, target.id, pending.jobs.filter((item) => item.phase === "waiting"), job.threadId, allowed)) return;
    pending.stage = "switching"; pending.sourceId = target.id; pending.targetId = next.id; pending.createdAt = now();
    delete pending.nextAttemptAt;
    await save();
    if (!allowed()) return;
    setStatus("switching", "候选账号实际额度不可用，正在切换下一个账号。" );
    await deps.switchAccount(next.id, target.id, allowed, stillNeedsSwitch(pending.jobs.filter(item => item.phase === "waiting"), job.threadId, allowed), job.threadId);
    deps.bridge.reset(); pending.stage = "switched"; await save();
    if (allowed()) setStatus("resuming", "已切换下一账号，等待核验额度后继续原任务。" );
    return;
  }
  if (!target?.identity?.userId || usage?.accountId !== target.identity.userId || usage.ordinaryUsageAllowed !== true) {
    failure("切换后尚未确认新账号可用，已暂停续任务，请在 Codex 中检查登录与额度。" );
    if (now() - pending.createdAt > 120000) { journal.pending = null; await save(); }
    return;
  }
  if (allowed()) setStatus(job.phase === "uncertain" ? "attention" : "resuming", job.phase === "uncertain"
    ? "未能确认账号或恢复结果，请检查原任务，未重复发送。" : "已请求原任务继续，正在确认任务状态。" );
}

module.exports = { resumePending };
