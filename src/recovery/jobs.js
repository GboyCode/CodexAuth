const { sameGoal } = require("../codex-goals");
const CONTINUE_PROMPT = "刚才任务因 Codex 账号额度耗尽而中断，CodexAuth 已切换账号。请基于本任务已有上下文和当前文件状态，继续完成我上一条请求中尚未完成的工作。先确认已完成的步骤，避免重复执行；保留原有模型、权限与审批要求。";
const GOAL_CONTINUE_PROMPT = "刚才本任务的目标因 Codex 账号额度耗尽而中断，CodexAuth 已切换账号并恢复原目标。请读取当前目标状态，基于已有上下文和文件进度继续原目标，遵守原预算、模型、权限与审批要求；避免重复已完成的步骤。";
const AUTH_REVOKED_CONTINUE_PROMPT = "刚才任务因原 Codex 账号登录失效而中断，CodexAuth 已自动切换到可用账号。请基于本任务已有上下文和当前文件状态，继续完成我上一条请求中尚未完成的工作。先确认已完成的步骤，避免重复执行；保留原有模型、权限与审批要求。";
const AUTH_REVOKED_GOAL_CONTINUE_PROMPT = "刚才本任务的目标因原 Codex 账号登录失效而中断，CodexAuth 已自动切换到可用账号并恢复原目标。请读取当前目标状态，基于已有上下文和文件进度继续原目标，遵守原预算、模型、权限与审批要求；避免重复已完成的步骤。";
const AUTH_REVOKED_TURN_RE = /^Your access token could not be refreshed because your refresh token (?:was revoked|has expired|was already used)\.(?:\s+Please log out and sign in again\.)?$/i;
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

const key = (id, turnId) => `${id}:${turnId}`;
const jobKey = (job) => job.failureKey ?? key(job.threadId, job.turnId);

module.exports = { jobKey, isQuotaFailure, isAuthRevocationFailure, recoveryJob, canRestart, localThreads, matchesJob, continuationPrompt, CONTINUE_PROMPT, AUTH_REVOKED_CONTINUE_PROMPT };
