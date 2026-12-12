const { QUOTA_MODE_ONLINE } = require("../quota/constants");
const { normalizeResetCredits } = require("../quota/local-records");
const { SOURCE: ONLINE_ACCOUNT_SOURCE } = require("../quota/online-accounts");
const identities = require("./identity");
const localQuota = require("./local-quota");
const indexStore = require("./account-store");

function quotaQueryStatus(previous, status) {
  const next = { checkedAt: status.checkedAt, error: status.error, code: status.code ?? null,
    httpStatus: status.httpStatus ?? null, retryAt: status.retryAt ?? null, source: status.source };
  return { ...next, lastFailure: status.error ? { ...next } : previous?.lastFailure ?? null };
}

async function saveDesktopQuotaStatus(scope, status) {
  return indexStore.mutateIndex(async (index) => {
    const account = index.accounts.find((item) => item.id === scope.accountId);
    if (!account || index.activeAccountId !== scope.accountId || account.lastSwitchedAt !== scope.since
      || Date.parse(account.onlineQuotaStatus?.checkedAt) > Date.parse(status.checkedAt)) return { write: false, value: false };
    account.onlineQuotaStatus = quotaQueryStatus(account.onlineQuotaStatus, status);
    return { value: true };
  });
}

function localStoredQuotaSnapshot(snapshot) {
  if (!snapshot || snapshot.source === QUOTA_MODE_ONLINE || snapshot.schemaVersion !== 2) return null;
  if (snapshot.source === ONLINE_ACCOUNT_SOURCE && (!snapshot.identityKey || !snapshot.authFingerprint || !snapshot.accountId)) return null;
  const session = localQuota.rateWindowHasDisplayData(snapshot.session) ? snapshot.session : null;
  const weekly = localQuota.rateWindowHasDisplayData(snapshot.weekly) ? snapshot.weekly : null;
  const strippedSession = !!snapshot.session && !session;
  const strippedWeekly = !!snapshot.weekly && !weekly;
  if (!session && !weekly && !snapshot.credits && !normalizeResetCredits(snapshot.resetCredits, snapshot.resetCredits?.checkedAt)) return null;
  return {
    ...snapshot,
    session,
    weekly,
    estimate:
      strippedSession || strippedWeekly
        ? {
            ...snapshot.estimate,
            available: false,
            reason: "\u7b49\u5f85\u65b0\u7684\u672c\u5730\u989d\u5ea6\u5feb\u7167",
          }
        : snapshot.estimate ?? null,
  };
}

async function saveAccountQuotaSnapshot(accountId, quota, expectedSince) {
  if (!accountId || !quota || !["local", "local-error", "local-desktop"].includes(quota.source)) return false;
  return indexStore.mutateIndex(async (index) => {
    if (index.activeAccountId !== accountId) return {value:false,write:false};
    const account = index.accounts.find((item) => item.id === accountId);
    if (!account) return { value: false, write: false };
    if (expectedSince !== undefined && account.lastSwitchedAt !== expectedSince) return { value: false, write: false };
    if (!quotaMatchesAccount(account, quota)) return { value: false, write: false };
    if (Date.parse(account.quotaSnapshot?.checkedAt) > Date.parse(quota.checkedAt)) return { value: false, write: false };
    const learned = quota.calibration && JSON.stringify(account.quotaCalibration) !== JSON.stringify(quota.calibration);
    if (learned) account.quotaCalibration = quota.calibration;
    const nextSnapshot = buildAccountQuotaSnapshot(quota, account.quotaSnapshot);
    const previous = JSON.stringify(account.quotaSnapshot ?? null);
    const next = JSON.stringify(nextSnapshot);
    if (previous === next && !learned) return { value: false, write: false };
    account.quotaSnapshot = nextSnapshot;
    account.quotaSnapshotUpdatedAt = new Date().toISOString();
    return { value: true };
  });
}

function quotaMatchesAccount(account, quota) {
  const accountPlan = account?.identity?.planType;
  const quotaPlan = quota?.planType;
  return localQuota.planTypesMatch(accountPlan, quotaPlan);
}

function newestResetCredits(...resets) {
  return resets.filter((reset) => normalizeResetCredits(reset, reset?.checkedAt) && Number.isFinite(Date.parse(reset.checkedAt)))
    .sort((a, b) => Date.parse(b.checkedAt) - Date.parse(a.checkedAt))[0] ?? null;
}

async function saveAccountResetCredits(accountId, reset) {
  if (!accountId || !newestResetCredits(reset)) return false;
  return indexStore.mutateIndex(async (index) => {
    if (index.activeAccountId !== accountId) return { value: false, write: false };
    const account = index.accounts.find((item) => item.id === accountId);
    if (!account) return { value: false, write: false };
    const previous = localStoredQuotaSnapshot(account.quotaSnapshot);
    const latest = newestResetCredits(reset, previous?.resetCredits);
    if (JSON.stringify(latest) === JSON.stringify(previous?.resetCredits)) return { value: false, write: false };
    account.quotaSnapshot = buildAccountQuotaSnapshot({
      ...(previous ?? { source: "local", planType: account.identity?.planType ?? null, session: null, weekly: null, credits: null, checkedAt: reset.checkedAt }),
      resetCredits: latest,
    });
    account.quotaSnapshotUpdatedAt = new Date().toISOString();
    return { value: true };
  });
}

function buildAccountQuotaSnapshot(quota, previous) {
  const {calibration, ...snapshot} = quota;
  return {...snapshot, resetCredits: newestResetCredits(snapshot.resetCredits, previous?.schemaVersion === 2 ? previous.resetCredits : null), schemaVersion:2};
}

async function cleanupMismatchedQuotaSnapshots() {
  await indexStore.mutateIndex(async (index) => {
    let changed = false;
    for (const account of index.accounts) {
      if (
        account.quotaSnapshot &&
        (account.quotaSnapshot.source === QUOTA_MODE_ONLINE || (account.quotaSnapshot.source === ONLINE_ACCOUNT_SOURCE
          ? account.quotaSnapshot.identityKey !== identities.identityKey(account.identity)
          : !quotaMatchesAccount(account, account.quotaSnapshot)))
      ) {
        delete account.quotaSnapshot;
        delete account.quotaSnapshotUpdatedAt;
        changed = true;
      }
    }
    return changed ? {} : { write: false };
  });
}

module.exports = {
  quotaQueryStatus,
  saveDesktopQuotaStatus,
  localStoredQuotaSnapshot,
  saveAccountQuotaSnapshot,
  newestResetCredits,
  saveAccountResetCredits,
  cleanupMismatchedQuotaSnapshots,
};
