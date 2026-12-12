const { powerMonitor } = require("electron");
const {
  createOnlineAccounts,
  SOURCE: ONLINE_ACCOUNT_SOURCE,
  responseError: onlineResponseError,
  requestJson: requestOnlineJson,
  parseUsage: parseOnlineUsage,
  USAGE_URL: ONLINE_USAGE_URL,
} = require("../quota/online-accounts");
const { createAutoQuotaRefresher } = require("../quota/auto-refresh");
const authMonitor = require("./auth-watcher");
const quotaCache = require("./quota-cache");
const platform = require("./config");
const identities = require("./identity");
const presenter = require("./account-views");
const notifications = require("./notifications");
const runtime = require("./runtime");
const quotaSnapshots = require("./snapshots");
const indexStore = require("./account-store");
const vault = require("./vault");

let initialTimer = null;
let tokenKeepAliveInterval = null;
let tokenKeepAliveWakeTimer = null;
let tokenKeepAliveInFlight = false;

// Publish a small display-only delta only after the index commit succeeds.
async function saveAccountChange(change) {
  const account = await indexStore.mutateIndex(change);
  if (!account) return;
  const view = presenter.normalizePublicAccount(account, null, null);
  const { id, quotaSnapshot, onlineQuotaStatus, needsReauth, reauthReason, accessTokenExpired } = view;
  const nextQuotaCheck = runtime.autoQuotaRefresher?.nextCheck(id) ?? null;
  notifications.broadcastStateChanged({ scope: "account-quota", id,
    patch: { nextQuotaCheck, quotaSnapshot, onlineQuotaStatus, needsReauth, reauthReason, accessTokenExpired } });
}

function getOnlineAccounts() {
  if (runtime.onlineAccounts) return runtime.onlineAccounts;
  runtime.onlineAccounts = createOnlineAccounts({
    runExclusive: indexStore.runAccountOperation,
    keepAliveEnabled: () => runtime.settings?.tokenKeepAlive !== false,
    resetEnabled: () => runtime.settings?.autoSwitchOnLimit === true && runtime.settings?.autoResetOnWeeklyLimit === true,
    readAccount: async (id) => {
      const index = await indexStore.readIndex();
      const account = index.accounts.find((item) => item.id === id);
      if (!account) return null;
      let current = null;
      try { current = await vault.readCurrentAuth(); } catch (error) { if (error.code !== "ENOENT") throw error; }
      const active = index.activeAccountId === id || (current && identities.identityKey(current.identity) === identities.identityKey(account.identity));
      if (active) return { account, active: true };
      const content = await vault.loadAccountAuth(id);
      const auth = identities.validateAuthJson(content);
      if (!account.identity?.userId || identities.identityKey(auth.identity) !== identities.identityKey(account.identity)) throw new Error("账号身份不匹配。");
      return { account, content, active: false };
    },
    validateRenewal: (before, after) => {
      const original = identities.validateAuthJson(before), updated = identities.validateAuthJson(after);
      if (identities.identityKey(original.identity) !== identities.identityKey(updated.identity)) throw new Error("续期返回的账号身份不匹配。");
    },
    saveAuth: (id, previous, next) => indexStore.mutateIndex(async (index) => {
      const account = index.accounts.find((item) => item.id === id);
      if (!account) throw Object.assign(new Error("账号已删除。"), { code: "TERMINAL_SAVE_AUTH" });
      const stored = await vault.loadAccountAuth(id);
      if (stored !== previous && stored !== next) throw Object.assign(new Error("账号凭据已改变。"), { code: "TERMINAL_SAVE_AUTH" });
      const auth = identities.validateAuthJson(next);
      if (identities.identityKey(account.identity) !== identities.identityKey(auth.identity)) throw Object.assign(new Error("续期身份不匹配。"), { code: "TERMINAL_SAVE_AUTH" });
      // Persist the rotated refresh token first. Retrying an index write must
      // never send the old refresh token again or overwrite the live auth file.
      if (stored !== next) await vault.saveAccountAuth(id, next);
      identities.markAccountAuthSnapshot(account, auth, next, new Date().toISOString(), { trustedLogin: true });
    }),
    saveQuota: (id, content, quota) => saveAccountChange(async (index) => {
      const account = index.accounts.find((item) => item.id === id);
      if (!account || await vault.loadAccountAuth(id) !== content || account.identity?.userId !== quota.accountId) throw new Error("账号状态已改变。");
      if (Date.parse(account.quotaSnapshot?.checkedAt) > Date.parse(quota.checkedAt)) return { write: false };
      account.quotaSnapshot = { ...quota, identityKey: identities.identityKey(account.identity) };
      account.quotaSnapshotUpdatedAt = quota.checkedAt;
      account.onlineQuotaStatus = quotaSnapshots.quotaQueryStatus(account.onlineQuotaStatus,
        { checkedAt: quota.checkedAt, error: null, source: "online-account" });
      delete account.needsReauth;
      delete account.reauthReason;
      delete account.reauthMarkedAt;
      return { value: account };
    }),
    saveResetAttempt: (id, content, attempt) => indexStore.mutateIndex(async (index) => {
      const account = index.accounts.find((item) => item.id === id);
      if (!account || await vault.loadAccountAuth(id) !== content || account.identity?.userId !== attempt.accountId) throw new Error("账号状态已改变。");
      account.autoResetAttempt = attempt;
    }),
    saveStatus: (id, content, status) => saveAccountChange(async (index) => {
      const account = index.accounts.find((item) => item.id === id);
      if (!account || await vault.loadAccountAuth(id) !== content) return { write: false };
      account.onlineQuotaStatus = quotaSnapshots.quotaQueryStatus(account.onlineQuotaStatus, status);
      if (status.needsReauth) {
        account.needsReauth = true;
        account.reauthReason = status.error;
        account.reauthMarkedAt = status.checkedAt;
      }
      return { value: account };
    }),
  });
  return runtime.onlineAccounts;
}

async function runTokenKeepAlivePass() {
  if (runtime.isQuitting || tokenKeepAliveInFlight || runtime.settings?.tokenKeepAlive === false) return;
  tokenKeepAliveInFlight = true;
  try {
    let index;
    try { index = await indexStore.readIndex(); } catch { return; }
    const current = await vault.readCurrentAuth().catch(() => null);
    const currentKey = current ? identities.identityKey(current.identity) : null;
    let renewedAny = false;
    runtime.lastKeepAliveAt = Date.now();
    for (const account of index.accounts) {
      if (runtime.isQuitting || runtime.settings?.tokenKeepAlive === false) break;
      if (account.needsReauth || account.id === index.activeAccountId) continue;
      if (currentKey && identities.identityKey(account.identity ?? {}) === currentKey) continue;
      try {
        const result = await getOnlineAccounts().keepAlive(account.id);
        if (result?.renewed) renewedAny = true;
      } catch { /* Best-effort background keep-alive. */ }
    }
    if (renewedAny && !runtime.isQuitting) notifications.broadcastStateChanged({ scope: "accounts" });
  } finally {
    tokenKeepAliveInFlight = false;
  }
}

function scheduleWakeTokenKeepAlive() {
  if (runtime.isQuitting) return;
  if (tokenKeepAliveWakeTimer) clearTimeout(tokenKeepAliveWakeTimer);
  // Delay wake-triggered renewal so Wi-Fi/VPN/proxy finishes reconnecting and
  // back-to-back resume + unlock-screen events collapse into a single pass.
  tokenKeepAliveWakeTimer = setTimeout(() => {
    tokenKeepAliveWakeTimer = null;
    if (!runtime.isQuitting) runTokenKeepAlivePass().catch(() => {});
  }, 15000);
  tokenKeepAliveWakeTimer.unref?.();
}

function startTokenKeepAlive() {
  if (tokenKeepAliveInterval) return;
  // Low-frequency keep-alive every 6 hours prevents inactive refresh tokens from silently expiring.
  tokenKeepAliveInterval = setInterval(() => {
    runTokenKeepAlivePass().catch(() => {});
  }, 6 * 3600000);
  tokenKeepAliveInterval.unref?.();
  // Run an initial deferred pass 90 seconds after startup so cold start stays snappy.
  initialTimer = setTimeout(() => {
    initialTimer = null;
    if (!runtime.isQuitting) runTokenKeepAlivePass().catch(() => {});
  }, 90000);
  initialTimer.unref?.();
  powerMonitor?.on?.("resume", onWake);
  powerMonitor?.on?.("unlock-screen", onWake);
}

function onWake() {
  if (runtime.isQuitting) return;
  authMonitor.scheduleAuthSync();
  scheduleWakeTokenKeepAlive();
  runtime.autoQuotaRefresher?.onWake();
}

// Read-only online check for the macOS active account. Never modifies or rotates auth.json.
async function refreshMacActiveAccountOnline(accountId) {
  if (!platform.isMac || runtime.isQuitting) return { refreshed: false };
  let current;
  try { current = await vault.readCurrentAuth(); } catch { return { refreshed: false }; }
  const currentKey = identities.identityKey(current.identity);
  const userId = current.identity?.userId;
  const accessToken = current.parsed?.tokens?.access_token;
  if (!currentKey || !userId || !accessToken) return { refreshed: false };
  const index = await indexStore.readIndex();
  const account = index.accounts.find((item) => item.id === accountId && identities.identityKey(item.identity ?? {}) === currentKey);
  if (!account || account.needsReauth) return { refreshed: false };

  let response;
  try {
    response = await requestOnlineJson(ONLINE_USAGE_URL, {
      headers: { Authorization: `Bearer ${accessToken}`, "ChatGPT-Account-Id": userId },
    });
  } catch {
    return { refreshed: false };
  }
  if (response.status !== 200) {
    if (response.status === 401) {
      authMonitor.checkActiveAuthRevocation({ force: true }).catch(() => {});
    }
    return { refreshed: false, httpStatus: response.status, retryAt: Date.now() + onlineResponseError(response).retryMs };
  }
  let parsedQuota;
  try {
    parsedQuota = {
      ...parseOnlineUsage(response.data, userId),
      authFingerprint: identities.fingerprint(current.content),
      identityKey: currentKey,
    };
  } catch {
    return { refreshed: false };
  }
  const saved = await indexStore.mutateIndex(async (nextIndex) => {
    const target = nextIndex.accounts.find((item) => item.id === accountId);
    if (!target || identities.identityKey(target.identity ?? {}) !== currentKey) return { write: false, value: false };
    if (Date.parse(target.quotaSnapshot?.checkedAt) > Date.parse(parsedQuota.checkedAt)) return { write: false, value: false };
    target.quotaSnapshot = parsedQuota;
    target.quotaSnapshotUpdatedAt = parsedQuota.checkedAt;
    target.onlineQuotaStatus = quotaSnapshots.quotaQueryStatus(target.onlineQuotaStatus, {
      checkedAt: parsedQuota.checkedAt, error: null, source: ONLINE_ACCOUNT_SOURCE,
    });
    return { value: true };
  });
  if (saved) {
    quotaCache.macQuotaCache.invalidate();
    quotaCache.localDataCache.invalidate();
    notifications.broadcastStateChanged({ scope: "quota" });
  }
  return { refreshed: saved === true };
}

function getAutoQuotaRefresher() {
  if (runtime.autoQuotaRefresher) return runtime.autoQuotaRefresher;
  runtime.autoQuotaRefresher = createAutoQuotaRefresher({
    listAccounts: async () => {
      const index = await indexStore.readIndex();
      return { activeAccountId: index.activeAccountId, accounts: index.accounts };
    },
    isBusy: () => runtime.isQuitting || runtime.accountLogin?.isBusy() === true,
    canRefreshActive: () => platform.isMac,
    refreshActiveAccount: (id) => refreshMacActiveAccountOnline(id),
    refreshBackupAccount: async (id) => {
      const result = await getOnlineAccounts().check(id, { force: true, manual: false });
      const index = await indexStore.readIndex();
      const account = index.accounts.find((item) => item.id === id);
      return {
        refreshed: Boolean(result?.quota),
        httpStatus: account?.onlineQuotaStatus?.httpStatus ?? null,
        retryAt: account?.onlineQuotaStatus?.retryAt ?? null,
      };
    },
  });
  return runtime.autoQuotaRefresher;
}

function configureAutoQuotaRefresher() {
  const enabled = runtime.settings?.autoRefreshQuota !== false;
  getAutoQuotaRefresher().configure(enabled);
}

function dispose() {
  powerMonitor?.removeListener?.("resume", onWake);
  powerMonitor?.removeListener?.("unlock-screen", onWake);
  runtime.autoQuotaRefresher?.stop();
  if (initialTimer) clearTimeout(initialTimer);
  if (tokenKeepAliveInterval) clearInterval(tokenKeepAliveInterval);
  if (tokenKeepAliveWakeTimer) clearTimeout(tokenKeepAliveWakeTimer);
  initialTimer = tokenKeepAliveInterval = tokenKeepAliveWakeTimer = null;
}

module.exports = {
  getOnlineAccounts,
  startTokenKeepAlive,
  refreshMacActiveAccountOnline,
  getAutoQuotaRefresher,
  configureAutoQuotaRefresher,
  dispose,
};
