const identities = require("./identity");
const quotaSnapshots = require("./snapshots");

function stripWindowEstimate(window) {
  if (!window) return window;
  const {
    estimatedUsedPercent,
    estimatedRemainingPercent,
    estimatedDeltaPercent,
    estimatedWeightedTokens,
    estimateCoefficient,
    estimateSamples,
    estimateTokenUsage,
    estimateWeightedTokens,
    estimateLatestAt,
    ...rest
  } = window;
  return rest;
}

function normalizePublicQuotaSnapshot(snapshot) {
  const stored = quotaSnapshots.localStoredQuotaSnapshot(snapshot);
  if (!stored) return null;
  const { authFingerprint, identityKey: snapshotIdentity, estimate, ...snapshotData } = stored;
  // Older accounts can have token-based estimates alongside the measured percentages.
  return { ...snapshotData, session: stripWindowEstimate(stored.session), weekly: stripWindowEstimate(stored.weekly) };
}

function normalizePublicAccount(account, activeId, currentIdentityKey) {
  const key = identities.identityKey(account.identity ?? {});
  const expiresAtMs = new Date(account.accessTokenExpiresAt ?? "").getTime();
  const accessTokenExpired = Number.isFinite(expiresAtMs)
    ? expiresAtMs <= Date.now()
    : account.accessTokenExpired ?? null;
  return {
    id: account.id,
    displayName: account.displayName,
    email: account.identity?.email ?? null,
    userId: account.identity?.userId ?? null,
    subject: account.identity?.subject ?? null,
    accountUserId: account.identity?.accountUserId ?? null,
    chatgptUserId: account.identity?.chatgptUserId ?? null,
    planType: account.identity?.planType ?? null,
    createdAt: account.createdAt,
    updatedAt: account.updatedAt,
    lastRefresh: account.lastRefresh ?? null,
    accessTokenExpiresAt: account.accessTokenExpiresAt ?? null,
    accessTokenExpired,
    refreshTokenRotatedAt: account.refreshTokenRotatedAt ?? null,
    needsReauth: account.needsReauth === true,
    reauthReason: account.reauthReason ?? null,
    reauthMarkedAt: account.reauthMarkedAt ?? null,
    lastSyncedAt: account.lastSyncedAt ?? null,
    lastSwitchedAt: account.lastSwitchedAt ?? null,
    quotaSnapshot: normalizePublicQuotaSnapshot(account.quotaSnapshot),
    quotaSnapshotUpdatedAt: account.quotaSnapshotUpdatedAt ?? null,
    onlineQuotaStatus: account.onlineQuotaStatus ?? null,
    isActive: account.id === activeId || (!!currentIdentityKey && key === currentIdentityKey),
  };
}

module.exports = {
  normalizePublicQuotaSnapshot,
  normalizePublicAccount,
};
