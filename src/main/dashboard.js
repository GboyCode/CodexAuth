const { accountSubscription } = require("../subscription");
const { combineBuckets } = require("../quota/local-records");
const { readLocalThreadAnchor } = require("../codex-desktop-bridge");
const { createDesktopQuotaReader } = require("../quota/desktop-quota");
const { SOURCE: ONLINE_ACCOUNT_SOURCE } = require("../quota/online-accounts");
const quotaCache = require("./quota-cache");
const platform = require("./config");
const identities = require("./identity");
const localQuota = require("./local-quota");
const notifications = require("./notifications");
const locations = require("./paths");
const preferences = require("./preferences");
const presenter = require("./account-views");
const quotaSnapshots = require("./snapshots");
const indexStore = require("./account-store");
const vault = require("./vault");

const desktopQuotaReader = createDesktopQuotaReader({
  getAnchor: () => platform.isWindows ? readLocalThreadAnchor(locations.codexDir()) : null,
  readUsage: (anchor) => quotaCache.quotaDesktopBridge.readUsage(anchor),
  getScope: dashboardScope,
  onUpdate: async (scope, quota) => {
    if (await quotaSnapshots.saveAccountQuotaSnapshot(scope.accountId, quota, scope.since)) {
      quotaCache.localDataCache.invalidate();
      notifications.broadcastStateChanged({ scope: "quota" });
    }
  },
  onStatus: async (scope, status) => {
    if (await quotaSnapshots.saveDesktopQuotaStatus(scope, status)) notifications.broadcastStateChanged({ scope: "quota" });
  },
});

async function dashboardScope() {
  await indexStore.waitForIndexMutations();
  const index = await indexStore.readIndex();
  let currentIdentityKey = null;
  try {
    const auth = await vault.readCurrentAuth();
    currentIdentityKey = identities.identityKey(auth.identity);
  } catch {
    currentIdentityKey = null;
  }

  const currentAccount = currentIdentityKey
    ? index.accounts.find((account) => identities.identityKey(account.identity ?? {}) === currentIdentityKey)
    : null;
  const activeAccount = !currentIdentityKey
    ? index.accounts.find((account) => account.id === index.activeAccountId)
    : null;
  const account = currentAccount ?? activeAccount ?? null;

  return {
    account: account ? presenter.normalizePublicAccount(account, index.activeAccountId, currentIdentityKey) : null,
    accountId: account?.id ?? null,
    hasCurrentAuth: !!currentIdentityKey,
    accountPlanType: account?.identity?.planType ?? null,
    accountQuotaSnapshot: presenter.normalizePublicQuotaSnapshot(account?.quotaSnapshot),
    accountQuotaCalibration: account?.quotaCalibration ?? null,
    settings: preferences.normalizeSettingsForState(index.settings),
    since: account?.lastSwitchedAt ?? null,
    mode: account?.lastSwitchedAt ? "since-account-switch" : "all-local",
  };
}

function resolveQuota(scope, latestQuota) {
  if (!scope.hasCurrentAuth) {
    return {
      source: "unavailable",
      checkedAt: new Date().toISOString(),
      planType: null,
      session: null,
      weekly: null,
      credits: null,
      error: "未检测到当前登录账号，暂不显示本机历史额度。",
    };
  }
  const compatibleLatest =
    latestQuota && scope.accountPlanType && latestQuota.planType && !localQuota.planTypesMatch(latestQuota.planType, scope.accountPlanType)
      ? null
      : latestQuota;
  const cachedQuota =
    !compatibleLatest && scope.accountQuotaSnapshot
      ? {
          ...scope.accountQuotaSnapshot,
          source: "account-cache",
          error: scope.since
            ? "当前账号切换后还没有新的额度快照，显示此账号上次保存的快照。"
            : null,
        }
      : null;
  return (
    compatibleLatest ??
    cachedQuota ?? {
      source: "unavailable",
      checkedAt: new Date().toISOString(),
      planType: null,
      session: null,
      weekly: null,
      credits: null,
      error: scope.since
        ? "切换后还没有新的本地额度快照。请在 Codex App 发起一次对话，生成本地日志后会自动更新。"
        : "本地 Codex 日志中暂未找到额度快照。",
    }
  );
}

async function readBestLocalQuota(scope, files, records) {
  const desktop = desktopQuotaReader.read(scope);
  if (!scope.hasCurrentAuth || !scope.since) return desktop;
  // A fresh desktop snapshot takes precedence. Skip the fallback SQL and bucket scan.
  const desktopAge = Date.now() - Date.parse(desktop?.checkedAt);
  if (desktop && desktopAge >= 0 && desktopAge <= 90000) return desktop;
  const local = await localQuota.readLatestLocalQuota({ since: scope.since, files, records });
  const sqlite = await localQuota.readLatestSqliteRateLimitQuota({since:scope.since, accountIdentity:scope.account});
  // Structured bucket snapshots outrank legacy errors that do not name a bucket.
  const logged = combineBuckets([local, sqlite]) ?? await localQuota.readLatestUsageLimitQuota({since:scope.since, accountIdentity:scope.account});
  // The desktop map describes the current account's pools; do not attach stale
  // Business pools from an old thread. Newer compatible logs remain a fallback.
  return desktop && (!logged || logged.limitId !== desktop.limitId || !localQuota.planTypesMatch(logged.planType, scope.accountPlanType) ||
    Date.parse(desktop.checkedAt) >= Date.parse(logged.checkedAt)) ? desktop : logged;
}

async function resolveQuotaWithMode(scope, files) {
  // Reuse one session snapshot for both quota and reset credits.
  const records = await localQuota.readLocalRecords(files, scope.since);
  const latestQuota = await readBestLocalQuota(scope, files, records);
  const baseQuota = resolveQuota(scope, latestQuota);
  const reset = await localQuota.readLocalResetCredits(scope, records);
  const quota = { ...baseQuota, resetCredits: quotaSnapshots.newestResetCredits(baseQuota.resetCredits, reset, scope.accountQuotaSnapshot?.resetCredits) };
  if (latestQuota && scope.accountId) await quotaSnapshots.saveAccountQuotaSnapshot(scope.accountId, quota, scope.since);
  else if (reset && scope.accountId) await quotaSnapshots.saveAccountResetCredits(scope.accountId, reset);
  return quota;
}

async function getQuota(options = {}) {
  const scope = await dashboardScope();
  if (platform.isMac) {
    if (!scope.hasCurrentAuth || !scope.accountId) return { quota: resolveQuota(scope, null), scope };
    if (options?.force === true) quotaCache.macQuotaCache.invalidate();
    return quotaCache.macQuotaCache.cached(quotaCache.macQuotaCache.buildQuotaKey(scope), async () => {
      // The menu bar and open panels share this cache. Prefer the bounded SQLite query; inspect at most
      // five recent session files when no structured SQLite snapshot exists.
      let latest = await localQuota.readLatestSqliteRateLimitQuota({ since: scope.since, accountIdentity: scope.account });
      if (!latest && Number.isFinite(Date.parse(scope.since))) {
        const files = (await quotaCache.macQuotaCache.getSessionFiles(locations.sessionsDir(), localQuota.walkSessionFiles)).slice(0, 5);
        latest = await localQuota.readLatestLocalQuota({ since: scope.since, files });
      }
      const storedOnline = scope.accountQuotaSnapshot?.source === ONLINE_ACCOUNT_SOURCE ? scope.accountQuotaSnapshot : null;
      const useStoredOnline = storedOnline && (!latest || Date.parse(storedOnline.checkedAt) > Date.parse(latest.checkedAt || 0));
      const quota = useStoredOnline ? storedOnline : resolveQuota(scope, latest);
      if (latest && !useStoredOnline) await quotaSnapshots.saveAccountQuotaSnapshot(scope.accountId, quota, scope.since);
      return { quota, scope, checkedAt: new Date().toISOString() };
    });
  }
  if (!scope.hasCurrentAuth) {
    return { quota: resolveQuota(scope, null), scope, checkedAt: new Date().toISOString() };
  }
  if (options?.force === true) quotaCache.localDataCache.invalidate();
  return quotaCache.localDataCache.cached(quotaCache.localDataCache.buildQuotaKey(scope), async () => {
    const files = await quotaCache.localDataCache.getSessionFiles(locations.sessionsDir(), localQuota.walkSessionFiles);
    const resolvedQuota = await resolveQuotaWithMode(scope, files);
    return {
      quota: resolvedQuota,
      scope,
      checkedAt: new Date().toISOString(),
    };
  });
}

async function getDashboard() {
  return { ...await getQuota(), usage: { available: false } };
}

async function getAllAccountsQuotaSummary() {
  await indexStore.waitForIndexMutations();
  const index = await indexStore.readIndex();
  let currentIdentityKey = null;
  try {
    const auth = await vault.readCurrentAuth();
    currentIdentityKey = identities.identityKey(auth.identity);
  } catch {
    currentIdentityKey = null;
  }

  const accounts = index.accounts.map((account) => {
    const key = identities.identityKey(account.identity ?? {});
    const isActive = account.id === index.activeAccountId || (!!currentIdentityKey && key === currentIdentityKey);
    const snapshot = presenter.normalizePublicQuotaSnapshot(account.quotaSnapshot);
    return {
      id: account.id,
      displayName: account.displayName,
      planType: account.identity?.planType ?? null,
      subscription: accountSubscription(account),
      isActive,
      onlineQuotaStatus: account.onlineQuotaStatus ?? null,
      quotaSnapshot: snapshot
        ? {
            source: snapshot.source,
            checkedAt: snapshot.checkedAt,
            isCachedSnapshot: !isActive,
            resetCredits: snapshot.resetCredits ?? null,
            additional: snapshot.additional ?? [],
            session: snapshot.session
              ? {
                  usedPercent: snapshot.session.usedPercent ?? null,
                  estimatedUsedPercent: snapshot.session.estimatedUsedPercent ?? null,
                  estimatedRemainingPercent:
                    snapshot.session.estimatedRemainingPercent ??
                    (snapshot.session.usedPercent != null ? Math.max(0, 100 - snapshot.session.usedPercent) : null),
                  estimatedDeltaPercent: snapshot.session.estimatedDeltaPercent ?? null,
                  windowMinutes: snapshot.session.windowMinutes ?? null,
                  resetsAt: snapshot.session.resetsAt ?? null,
                }
              : null,
            weekly: snapshot.weekly
              ? {
                  usedPercent: snapshot.weekly.usedPercent ?? null,
                  estimatedUsedPercent: snapshot.weekly.estimatedUsedPercent ?? null,
                  estimatedRemainingPercent:
                    snapshot.weekly.estimatedRemainingPercent ??
                    (snapshot.weekly.usedPercent != null ? Math.max(0, 100 - snapshot.weekly.usedPercent) : null),
                  estimatedDeltaPercent: snapshot.weekly.estimatedDeltaPercent ?? null,
                  windowMinutes: snapshot.weekly.windowMinutes ?? null,
                  resetsAt: snapshot.weekly.resetsAt ?? null,
                }
              : null,
          }
        : null,
    };
  });

  return { accounts, checkedAt: new Date().toISOString() };
}

module.exports = {
  desktopQuotaReader,
  dashboardScope,
  resolveQuotaWithMode,
  getQuota,
  getDashboard,
  getAllAccountsQuotaSummary,
};
