const fs = require("node:fs/promises");
const path = require("node:path");
const { AUTH_REVOKED_REASON } = require("../auth-revocation");
const { createAutoRecovery, POLL_MS } = require("../auto-recovery");
const { createGoalBridge } = require("../codex-goals");
const { createMacRecovery } = require("../mac-recovery");
const { resolveLoginExecutable } = require("../account-login");
const { createRecoveryCountdown } = require("../recovery-countdown");
const { createDesktopBridge, readLocalThreadAnchor, readLocalThreadMetadata } = require("../codex-desktop-bridge");
const { quotaFromDesktopUsage } = require("../quota/desktop-quota");
const { requestJson: requestOnlineJson, USAGE_URL: ONLINE_USAGE_URL } = require("../quota/online-accounts");
const accountActions = require("./account-actions");
const authMonitor = require("./auth-watcher");
const quotaCache = require("./quota-cache");
const platform = require("./config");
const dashboardService = require("./dashboard");
const storage = require("./files");
const identities = require("./identity");
const notifications = require("./notifications");
const quotaRefresh = require("./quota-refresh");
const locations = require("./paths");
const runtime = require("./runtime");
const quotaSnapshots = require("./snapshots");
const indexStore = require("./account-store");
const vault = require("./vault");
const windowManager = require("./windows");

let autoRecoveryTimer = null;

function configureAutoRecovery() {
  if (!runtime.autoRecovery) return;
  runtime.autoRecovery.configure(runtime.settings?.autoSwitchOnLimit === true, runtime.settings?.autoSwitchEnabledAt);
  runtime.autoRecovery.tick().catch(() => {});
  if (!runtime.settings?.autoSwitchOnLimit) {
    clearInterval(autoRecoveryTimer);
    autoRecoveryTimer = null;
  } else if (!autoRecoveryTimer) {
    autoRecoveryTimer = setInterval(() => runtime.autoRecovery.tick().catch(() => {}), POLL_MS);
    autoRecoveryTimer.unref?.();
  }
}

async function markAccountRevokedDirect(accountId) {
  const changed = await indexStore.mutateIndex(async (index) => {
    const account = index.accounts.find((item) => item.id === accountId);
    if (!account || account.needsReauth) return { value: false, write: false };
    account.needsReauth = true;
    account.reauthReason = AUTH_REVOKED_REASON;
    account.reauthMarkedAt = new Date().toISOString();
    return { value: true };
  });
  if (changed) {
    quotaCache.localDataCache.invalidate();
    notifications.broadcastStateChanged();
  }
  return changed === true;
}

// Read-only confirmation that the active account's login is actually revoked before
// auto-recovery switches away from it. Never rewrites auth.json or refreshes tokens.
async function verifyActiveAccountRevoked(accountId) {
  let current;
  try { current = await vault.readCurrentAuth(); } catch { return false; }
  const currentKey = identities.identityKey(current.identity);
  if (!currentKey) return false;
  const index = await indexStore.readIndex();
  const account = index.accounts.find((item) => item.id === accountId && identities.identityKey(item.identity ?? {}) === currentKey);
  if (!account) return false;
  if (account.needsReauth) return true;
  if (await authMonitor.checkActiveAuthRevocation({ force: true }).catch(() => false)) return true;
  const refreshedIndex = await indexStore.readIndex();
  if (refreshedIndex.accounts.find((item) => item.id === accountId)?.needsReauth) return true;
  const userId = current.identity?.userId;
  const accessToken = current.parsed?.tokens?.access_token;
  if (!userId || !accessToken) return false;
  try {
    const response = await requestOnlineJson(ONLINE_USAGE_URL, {
      headers: { Authorization: `Bearer ${accessToken}`, "ChatGPT-Account-Id": userId },
    });
    if (response.status === 401) {
      await markAccountRevokedDirect(accountId);
      return true;
    }
    return false;
  } catch {
    return false;
  }
}

async function startAutoRecovery() {
  if (runtime.autoRecovery || (platform.isMac && !runtime.settings?.autoSwitchOnLimit)) return;
  const journalPath = path.join(locations.storeRoot(), "auto-recovery.json");
  runtime.recoveryCountdown = createRecoveryCountdown({ createWindow: windowManager.createRecoveryCountdownWindow,
    getSeconds: () => runtime.settings?.autoSwitchCountdownSeconds });
  const goals = createGoalBridge({ codexHome: locations.codexDir(), ...(platform.isMac ? { resolveExecutable: resolveLoginExecutable } : {}) });
  const recoveryBridge = platform.isMac
    ? createMacRecovery({ home: locations.codexDir(), goals, readAuth: vault.readCurrentAuth })
    : createDesktopBridge({ goals });
  runtime.autoRecovery = createAutoRecovery({
    isPaused: () => runtime.accountLogin?.isBusy() === true,
    requireSourceLimit: platform.isMac,
    bridge: platform.isMac ? recoveryBridge : { ...recoveryBridge, readUsage: (anchor) => readRecoveryUsage(recoveryBridge, anchor) },
    getAnchor: () => readLocalThreadAnchor(locations.codexDir()),
    getLocalThreads: platform.isMac ? undefined : options => readLocalThreadMetadata(locations.codexDir(), options),
    loadJournal: async () => {
      try { return JSON.parse(await fs.readFile(journalPath, "utf8")); }
      catch (error) { if (error.code === "ENOENT") return null; throw new Error("无法读取自动恢复记录，请检查 auto-recovery.json。"); }
    },
    saveJournal: (journal) => storage.writeJsonAtomic(journalPath, journal),
    beforeSwitch: (details, signal) => runtime.recoveryCountdown.request(details, signal),
    verifySourceRevoked: (accountId) => verifyActiveAccountRevoked(accountId),
    markSourceRevoked: (accountId) => indexStore.runAccountOperation(() => markAccountRevokedDirect(accountId)),
    runAccountOperation: indexStore.runAccountOperation,
    checkCandidate: (id, allowed, force = false) => quotaRefresh.getOnlineAccounts().check(id, { allowed, force }),
    resetEnabled: () => platform.isWindows && runtime.settings?.autoResetOnWeeklyLimit === true,
    readResetCandidate: (id, allowed) => indexStore.runAccountOperation(() => quotaRefresh.getOnlineAccounts().readResetCreditLocked(id, { allowed })),
    resetCandidate: (id, sourceId, allowed, beforeConsume, expectedCredit) => indexStore.runAccountOperation(async () => {
      const index = await indexStore.readIndex();
      const current = await vault.readCurrentAuth();
      const source = index.accounts.find((account) => account.id === sourceId);
      if (!allowed() || !index.settings.autoSwitchOnLimit || !index.settings.autoResetOnWeeklyLimit
        || !source || identities.identityKey(source.identity) !== identities.identityKey(current.identity)) {
        return { available: null, reason: "账号或自动用卡设置已改变，未使用重置卡。" };
      }
      return quotaRefresh.getOnlineAccounts().consumeResetLocked(id, { allowed, beforeConsume, expectedCredit });
    }),
    getAccounts: async () => {
      const index = await indexStore.readIndex();
      const current = await vault.readCurrentAuth();
      const active = index.accounts.find((account) => identities.identityKey(account.identity) === identities.identityKey(current.identity));
      return { accounts: index.accounts, activeAccountId: active?.id ?? null, activeSince: Date.parse(active?.lastSwitchedAt) || 0 };
    },
    switchAccount: (targetId, sourceId, allowed, checkJobs, threadId) => indexStore.runAccountOperation(async () => {
      const index = await indexStore.readIndex();
      const current = await vault.readCurrentAuth();
      const source = index.accounts.find((account) => account.id === sourceId);
      const target = index.accounts.find((account) => account.id === targetId);
      if (!allowed() || index.settings.autoSwitchOnLimit !== true) throw new Error("自动恢复已关闭。");
      if (!source || identities.identityKey(source.identity) !== identities.identityKey(current.identity)) throw new Error("当前账号已改变，已取消自动切换。");
      if (!target || target.needsReauth) throw new Error("备用账号不可用，请重新登录。");
      // Validate the encrypted snapshot before changing the active auth file.
      identities.validateAuthJson(await vault.loadAccountAuth(targetId));
      const checked = await quotaRefresh.getOnlineAccounts().checkLocked(targetId, { allowed });
      if (checked.available !== true) {
        const error = new Error(checked.reason || "备用账号的在线额度不足或未知，已取消自动切换。");
        error.code = "ONLINE_PREFLIGHT";
        throw error;
      }
      if (!allowed()) throw new Error("自动恢复已关闭。");
      await accountActions.switchAccountLocked(targetId, { restartCodex: true, allowed,
        beforeMacQuit: platform.isMac ? () => recoveryBridge.beforeQuit(checkJobs) : undefined,
        openMacThread: platform.isMac ? () => recoveryBridge.openThread(threadId) : undefined });
    }),
    onStatus: () => notifications.broadcastStateChanged(),
  });
  configureAutoRecovery();
}

async function readRecoveryUsage(bridge, anchor) {
  const scope = await dashboardService.dashboardScope();
  const usage = await bridge.readUsage(anchor);
  try {
    const current = await dashboardService.dashboardScope();
    if (current.accountId === scope.accountId && current.since === scope.since) {
      const quota = quotaFromDesktopUsage(usage, current, new Date().toISOString());
      if (quota && await quotaSnapshots.saveAccountQuotaSnapshot(current.accountId, quota, current.since)) {
        quotaCache.localDataCache.invalidate();
        notifications.broadcastStateChanged({ scope: "quota" });
      }
    }
  } catch { /* Saving the final snapshot must not stop an authorized recovery. */ }
  return usage;
}

function dispose() {
  if (autoRecoveryTimer) clearInterval(autoRecoveryTimer);
  runtime.autoRecovery?.configure(false, null);
}

module.exports = {
  configureAutoRecovery,
  startAutoRecovery,
  dispose,
};
