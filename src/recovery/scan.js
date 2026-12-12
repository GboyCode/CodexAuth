const { recoveryJob, localThreads, jobKey } = require("./jobs");
const THREAD_CACHE_MS = 30000;
const MAX_THREAD_READS = 64;

async function scanThreads({ deps, cutoff, anchor, allowed, cache, now, handled }) {
  const list = await deps.bridge.listThreads(anchor);
  if (!allowed()) return;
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
    if (!job || handled.has(jobKey(job))) continue;
    if (job.switchOnly) {
      if (!finished || job.completedAt > finished.completedAt) finished = job;
    } else failures.push({ ...job });
  }
  if (!failures.length && finished && !pendingReads.size) failures.push({ ...finished });
  return { list, metadata, failures };
}

module.exports = { scanThreads };
