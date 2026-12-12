function hasResetPassed(snapshot, now) {
  if (!snapshot) return false;
  const checkedAt = Date.parse(snapshot.checkedAt);
  const windows = [snapshot.session, snapshot.weekly].filter(Boolean);
  return windows.some((win) => {
    const resetsAtMs = Number(win.resetsAt) * 1000;
    if (!Number.isFinite(resetsAtMs) || resetsAtMs <= 0) return false;
    if (resetsAtMs > now) return false;
    // Only recheck if the last snapshot was taken before the reset boundary.
    return !Number.isFinite(checkedAt) || checkedAt < resetsAtMs;
  });
}

function accountNeedsQuotaRefresh(account, now, maxAgeMs) {
  if (!account || account.needsReauth) return false;
  const retryAt = Number(account.onlineQuotaStatus?.retryAt);
  if (Number.isFinite(retryAt) && retryAt > now) return false;
  const snapshot = account.quotaSnapshot;
  if (!snapshot) return true;
  if (hasResetPassed(snapshot, now)) return true;
  const checkedAt = Date.parse(snapshot.checkedAt);
  if (!Number.isFinite(checkedAt)) return true;
  return now - checkedAt >= maxAgeMs;
}

function earliestAccountResetMs(account, now) {
  if (!account || account.needsReauth) return null;
  const snapshot = account.quotaSnapshot;
  if (!snapshot) return null;
  let earliest = null;
  for (const win of [snapshot.session, snapshot.weekly]) {
    if (!win) continue;
    const used = Number(win.usedPercent);
    const resetsAtMs = Number(win.resetsAt) * 1000;
    if (!Number.isFinite(resetsAtMs) || resetsAtMs <= now) continue;
    if (Number.isFinite(used) && used <= 0) continue;
    if (earliest === null || resetsAtMs < earliest) earliest = resetsAtMs;
  }
  return earliest;
}

function earliestUpcomingResetMs(accounts, now) {
  let earliest = null;
  for (const account of accounts ?? []) {
    const candidate = earliestAccountResetMs(account, now);
    if (candidate !== null && (earliest === null || candidate < earliest)) earliest = candidate;
  }
  return earliest;
}

function spaceApart(candidate, otherTimestamps, minGapMs, extraJitter) {
  if (minGapMs <= 0 || !otherTimestamps.length) return candidate;
  const sorted = [...otherTimestamps].sort((a, b) => a - b);
  let dueAt = candidate;
  for (const ts of sorted) {
    if (Math.abs(dueAt - ts) < minGapMs) {
      dueAt = ts + minGapMs + extraJitter();
    }
  }
  return dueAt;
}

function retryDelay(failures) {
  return Math.min(300000, 5000 * 2 ** Math.min(failures, 6));
}

function backoffDeadline(result, attemptedAt, delay) {
  const server = Number(result.retryAt);
  return Math.max(attemptedAt + delay, Number.isFinite(server) ? server : 0);
}

module.exports = { accountNeedsQuotaRefresh, hasResetPassed, earliestUpcomingResetMs, earliestAccountResetMs, spaceApart, retryDelay, backoffDeadline };
