// Explicit allowlist. Never include accounts, paths, free-form errors or recovery journals.
function diagnosticReport({ version, platform, accounts, settings, schedule, recovery, keepAliveAt }) {
  return {
    version, platform,
    accountCount: accounts.length,
    needsSignIn: accounts.filter(account => account.needsReauth).length,
    failedChecks: accounts.filter(account => account.onlineQuotaStatus?.error).length,
    autoRefresh: settings.autoRefreshQuota !== false,
    keepAlive: settings.tokenKeepAlive !== false,
    lastKeepAliveCheck: keepAliveAt,
    recovery: recovery?.state ?? "disabled",
    lastScheduleSync: schedule?.lastSyncAt ?? null,
    lastQuotaAttempt: schedule?.lastRunAt ?? null,
    scheduleRetry: schedule?.retryAt ?? null,
    rateLimitUntil: schedule?.globalBackoffUntil || null,
  };
}

module.exports = { diagnosticReport };
