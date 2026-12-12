const { normalizePlanType } = require("./quota/token-math");
const { sameGoal } = require("./codex-goals");
const { canResetAccount } = require("./quota/reset-credits");

const CONTINUE_PROMPT = "刚才任务因 Codex 账号额度耗尽而中断，CodexAuth 已切换账号。请基于本任务已有上下文和当前文件状态，继续完成我上一条请求中尚未完成的工作。先确认已完成的步骤，避免重复执行；保留原有模型、权限与审批要求。";
const GOAL_CONTINUE_PROMPT = "刚才本任务的目标因 Codex 账号额度耗尽而中断，CodexAuth 已切换账号并恢复原目标。请读取当前目标状态，基于已有上下文和文件进度继续原目标，遵守原预算、模型、权限与审批要求；避免重复已完成的步骤。";
const AUTH_REVOKED_CONTINUE_PROMPT = "刚才任务因原 Codex 账号登录失效而中断，CodexAuth 已自动切换到可用账号。请基于本任务已有上下文和当前文件状态，继续完成我上一条请求中尚未完成的工作。先确认已完成的步骤，避免重复执行；保留原有模型、权限与审批要求。";
const AUTH_REVOKED_GOAL_CONTINUE_PROMPT = "刚才本任务的目标因原 Codex 账号登录失效而中断，CodexAuth 已自动切换到可用账号并恢复原目标。请读取当前目标状态，基于已有上下文和文件进度继续原目标，遵守原预算、模型、权限与审批要求；避免重复已完成的步骤。";
const AUTH_REVOKED_TURN_RE = /^Your access token could not be refreshed because your refresh token (?:was revoked|has expired|was already used)\.(?:\s+Please log out and sign in again\.)?$/i;
const POLL_MS = 3000;
const THREAD_CACHE_MS = 30000;
const MAX_THREAD_READS = 64;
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

function isQuotaFailure(result, since = 0) {
  const thread = result?.thread, turn = result?.turns?.[0];
  const code = turn?.error?.codexErrorInfo;
  const message = typeof turn?.error?.message === "string" ? turn.error.message.trim() : "";
  // Native compaction failures wrap the same quota error, but read_thread
  // drops its codexErrorInfo. Unwrap only this one observed native prefix.
  const quotaMessage = message.replace(/^Error running remote compact task: /, "");
  // Desktop read_thread can omit codexErrorInfo for both workspace credits and
  // Plus usage limits. Match known native templates in the failed turn's error;
  // a stale widget snapshot (e.g. 99% used) is never the exhaustion trigger.
  // Newer desktop errors link to /settings/usage; older ones include /codex.
  const nativeQuotaMessage = /^Your workspace is out of credits\. Add credits to continue\.$/i.test(quotaMessage)
    || /^You['’]ve hit your usage limit\. Upgrade to Pro \(https:\/\/chatgpt\.com\/explore\/pro\), visit https:\/\/chatgpt\.com\/(?:codex\/)?settings\/usage to purchase more credits or try again at [^\r\n]{1,80}\.$/i.test(quotaMessage);
  const missingCodeQuota = (code == null || code === "other")
    && nativeQuotaMessage;
  // Do not infer exhaustion from 429, arbitrary transcripts, or tool/image failures.
  return thread?.kind === "codex" && thread.hostId === "local"
    && thread.status?.type !== "active" && turn?.status === "failed"
    && (code === "usageLimitExceeded" || missingCodeQuota || (code === "other" && /\busage_limit_reached\b/.test(message)))
    && Number.isFinite(turn.completedAt) && turn.completedAt * 1000 >= since;
}

function isAuthRevocationFailure(result, since = 0) {
  const thread = result?.thread, turn = result?.turns?.[0];
  const code = turn?.error?.codexErrorInfo ?? turn?.error?.codex_error_info;
  const message = typeof turn?.error?.message === "string" ? turn.error.message.trim() : "";
  const unwrapped = message.replace(/^Error running remote compact task: /, "");
  const allowedCode = code == null || code === "unauthorized" || code === "other";
  return thread?.kind === "codex" && thread.hostId === "local"
    && thread.status?.type !== "active" && turn?.status === "failed"
    && allowedCode && AUTH_REVOKED_TURN_RE.test(unwrapped)
    && Number.isFinite(turn.completedAt) && turn.completedAt * 1000 >= since;
}

function continuationPrompt(job) {
  if (job?.authRevoked) {
    return job.goal ? AUTH_REVOKED_GOAL_CONTINUE_PROMPT : AUTH_REVOKED_CONTINUE_PROMPT;
  }
  return job?.goal ? GOAL_CONTINUE_PROMPT : CONTINUE_PROMPT;
}

function recoveryJob(result, since = 0) {
  const { thread, goal, turns } = result ?? {};
  const turn = turns?.[0];
  if (thread?.kind !== "codex" || thread.hostId !== "local" || thread.status?.type === "active"
    || ["inProgress", "running"].includes(turn?.status)) return null;
  if ((!goal || goal.status === "complete") && result.endedAtQuota && turn?.status === "completed" && Number.isFinite(turn.completedAt)
    && turn.completedAt * 1000 >= since) {
    return { threadId: thread.id, turnId: turn.id, phase: "waiting", switchOnly: true, completedAt: turn.completedAt };
  }
  if (goal) {
    if (!["usageLimited", "active"].includes(goal.status)
      || (goal.tokenBudget !== null && goal.tokensUsed >= goal.tokenBudget)) return null;
    let authRevoked = false;
    if (goal.status === "usageLimited") {
      if (!Number.isFinite(goal.updatedAt) || goal.updatedAt < since) return null;
    } else {
      const quotaFailed = isQuotaFailure(result, since);
      const revokedFailed = !quotaFailed && isAuthRevocationFailure(result, since);
      if ((!quotaFailed && !revokedFailed) || goal.createdAt > turn.completedAt * 1000 + 1000) return null;
      authRevoked = revokedFailed;
    }
    return { threadId: thread.id, turnId: turn?.id ?? null, phase: "waiting", goal,
      ...(authRevoked ? { authRevoked: true } : {}),
      failureKey: `${thread.id}:goal:${goal.goalId}:${turn?.id ?? goal.updatedAt}` };
  }
  if (isQuotaFailure(result, since)) return { threadId: thread.id, turnId: turn.id, phase: "waiting" };
  if (isAuthRevocationFailure(result, since)) return { threadId: thread.id, turnId: turn.id, phase: "waiting", authRevoked: true };
  return null;
}

function matchesJob(result, job, since = 0) {
  const fresh = recoveryJob(result, since);
  return !!fresh && fresh.turnId === job.turnId && !!fresh.switchOnly === !!job.switchOnly
    && !!fresh.authRevoked === !!job.authRevoked && (job.goal
    ? sameGoal(fresh.goal, job.goal) && fresh.goal.updatedAt === job.goal.updatedAt && fresh.goal.status === job.goal.status
    : !fresh.goal);
}

function localThreads(list) {
  return [...(list?.pinnedThreads ?? []), ...(list?.threads ?? [])]
    .filter((thread) => thread.kind === "codex" && thread.hostId === "local");
}

function canRestart(list) {
  if (list?.unavailableHosts?.length || list?.unavailableSources?.length) return false;
  // The list API has no pagination. A full page cannot prove all tasks are idle.
  if ((list?.threads?.length ?? 0) >= 50 && list.localCoverageComplete !== true) return false;
  return !localThreads(list).some((thread) => ["active", "running", "inProgress"].includes(thread.status?.type ?? thread.status));
}

function createAutoRecovery(deps) {
  const now = deps.now ?? Date.now;
  let enabled = false, since = 0, generation = 0, busy = false, journal = null, warningAbort = null, scanFailed = false;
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
  const key = (id, turnId) => `${id}:${turnId}`;
  const jobKey = (job) => job.failureKey ?? key(job.threadId, job.turnId);
  const failure = (message) => setStatus("attention", message);
  async function dismissJobs(jobs, state, message) {
    journal.handled = [...new Set([...journal.handled, ...jobs.map(jobKey)])].slice(-1000);
    journal.pending = null;
    await save();
    setStatus(state, message);
  }
  async function checkedCandidate(accounts, activeId, allowed) {
    const checked = new Map(accounts.map((account) => [account.id, account]));
    for (const { account } of rankAccounts(accounts, activeId, journal.excluded, now())) {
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
      : rankAccounts(freshAccounts.accounts, sourceId, journal.excluded, now()).some((item) => item.account.id === target.id);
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
      delete journal.excluded[target.id];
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
  function configure(nextEnabled, nextSince) {
    const next = nextEnabled === true;
    if (enabled === next && since === nextSince) return;
    sourceRetry = null;
    enabled = next; since = Number(nextSince) || now(); generation += 1;
    scanFailed = false;
    warningAbort?.abort();
    cache.clear();
    setStatus(enabled ? "watching" : "disabled", enabled ? "正在监听额度耗尽的任务。" : "未开启自动切换与续任务。" );
  }
  function invalidate() {
    sourceRetry = null;
    generation += 1;
    warningAbort?.abort();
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
        return;
      }
      const anchor = await deps.getAnchor();
      if (!anchor || !allowed()) return;
      const list = await deps.bridge.listThreads(anchor);
      if (!allowed()) return;
      const cutoff = Math.max(since, accounts.activeSince || 0);
      const goals = await deps.bridge.listGoals?.() ?? [];
      if (!allowed()) return;
      const goalMap = new Map(goals.map(goal => [goal.threadId, goal]));
      const recentGoals = goals.filter(goal => goal.updatedAt >= cutoff).map(goal => goal.threadId);
      const metadata = deps.getLocalThreads ? await deps.getLocalThreads({ cutoff, recentGoals }) : null;
      if (!allowed()) return;
      const candidates = new Map(localThreads(list).map(thread => [thread.id, thread]));
      for (const thread of metadata ?? []) {
        if (!candidates.has(thread.id)) candidates.set(thread.id, { ...thread, kind: "codex", hostId: "local" });
      }
      const work = [];
      for (const thread of candidates.values()) {
        const goal = goalMap.get(thread.id);
        if ((thread.status?.type ?? thread.status) === "active"
          || Math.max(Number(thread.updatedAt) * 1000 || 0, goal?.updatedAt ?? 0) < cutoff) {
          candidates.delete(thread.id);
          continue;
        }
        const signature = JSON.stringify([cutoff, thread.updatedAt, thread.status, goal]);
        const entry = cache.get(thread.id);
        if (entry?.signature !== signature || entry.running || now() - entry.checkedAt >= THREAD_CACHE_MS) {
          work.push({ id: thread.id, signature, checkedAt: entry?.checkedAt ?? -Infinity });
        }
      }
      for (const id of cache.keys()) if (!candidates.has(id)) cache.delete(id);
      // Keep small summaries only. Oldest-first prevents a busy thread starving the rest.
      work.sort((a, b) => a.checkedAt - b.checkedAt);
      for (const { id, signature } of work.slice(0, MAX_THREAD_READS)) {
        const result = await deps.bridge.readThread(id);
        if (!allowed()) return;
        const current = deps.bridge.listGoals ? { ...result, goal: goalMap.get(id) ?? null } : result;
        cache.set(id, { signature, checkedAt: now(), job: recoveryJob(current, cutoff),
          running: ["inProgress", "running"].includes(result.turns?.[0]?.status) });
      }
      const pendingReads = new Set(work.slice(MAX_THREAD_READS).map(item => item.id));
      const failures = [];
      let finished = null;
      for (const id of candidates.keys()) {
        if (pendingReads.has(id)) continue;
        const job = cache.get(id)?.job;
        if (!job || journal.handled.includes(jobKey(job))) continue;
        if (job.switchOnly) {
          if (!finished || job.completedAt > finished.completedAt) finished = job;
        } else failures.push({ ...job });
      }
      if (!failures.length && finished && !pendingReads.size) failures.push({ ...finished });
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
