// The outer ring is the session window, the inner ring is the weekly window.
function remainingQuota(window, now = Date.now()) {
  const used = window?.usedPercent;
  if (!Number.isFinite(used) || used < 0 || used > 100) return null;
  if (window.resetsAt > 0 && window.resetsAt * 1000 <= now) return null;
  return Math.round(100 - used);
}

function formatQuotaTitle(session, weekly) {
  if (session === null && weekly === null) return "";
  const value = percent => (percent === null ? "—" : `${percent}%`).padStart(3, " ");
  return `5h ${value(session)}\n7d ${value(weekly)}`;
}

module.exports = { remainingQuota, formatQuotaTitle };
