const crypto = require("node:crypto");
const fs = require("node:fs/promises");
const fsSync = require("node:fs");
const path = require("node:path");
const { readAuthRevocation, AUTH_REVOKED_REASON } = require("../auth-revocation");
const { credentialFileExtension } = require("../platform-support");
const quotaCache = require("./quota-cache");
const platform = require("./config");
const storage = require("./files");
const identities = require("./identity");
const notifications = require("./notifications");
const locations = require("./paths");
const runtime = require("./runtime");
const indexStore = require("./account-store");
const subscriptions = require("./subscriptions");
const vault = require("./vault");

let authWatcher;
let authSyncTimer;
let authSyncInterval;
let authSyncInFlight = false;
let authSyncPending = false;
let authRevocationInterval = null;
let authRevocationSignature = null;

const AUTH_REVOCATION_POLL_MS = 90000;
const reauthCheckTimers = new Map();

async function syncCurrentAuthToStoredAccount() {
  return indexStore.runAccountOperation(syncCurrentAuthToStoredAccountLocked);
}

async function syncCurrentAuthToStoredAccountLocked() {
  await storage.ensureStoreDirs();
  const current = await vault.readCurrentAuth();
  const currentKey = identities.identityKey(current.identity);
  if (!currentKey) return false;

  return indexStore.mutateIndex(async (index) => {
    let account = index.accounts.find((item) => identities.identityKey(item.identity ?? {}) === currentKey);
    let isNewAccount = false;
    const now = new Date().toISOString();
    if (!account) {
      if ((index.deletedIdentityKeys ?? []).includes(currentKey)) {
        return { value: false, write: false };
      }
      const diskInstallationId = await identities.readCodexInstallationId();
      const usedIds = new Set(index.accounts.map((item) => identities.normalizeInstallationId(item.installationId)).filter(Boolean));
      const installationId = diskInstallationId && !usedIds.has(diskInstallationId) ? diskInstallationId : undefined;
      account = identities.createAccountRecord(current, identities.safeAccountName("", current.identity), now, { installationId });
      account.autoImportedAt = now;
      index.accounts.push(account);
      isNewAccount = true;
    }

    const installationIdMissing = !identities.normalizeInstallationId(account.installationId);
    if (isNewAccount || installationIdMissing) {
      identities.ensureUniqueAccountInstallationIds(index, currentKey, await identities.readCodexInstallationId());
    }

    const nextFingerprint = identities.fingerprint(current.content);
    const nextLastRefresh = identities.authLastRefresh(current.parsed);
    const activeChanged = index.activeAccountId !== account.id;
    if (!isNewAccount && !installationIdMissing && account.authFingerprint === nextFingerprint && account.lastRefresh === nextLastRefresh) {
      if (activeChanged) {
        account.lastSwitchedAt = now;
        index.activeAccountId = account.id;
        quotaCache.localDataCache.invalidate();
        quotaCache.macQuotaCache.invalidate();
        quotaCache.quotaDesktopBridge.reset();
        return { value: true };
      }
      return { value: false, write: false };
    }

    if (!isNewAccount && identities.hasNewLoginSnapshot(account, current)) {
      // Back up the previous vault snapshot before overwriting on refresh-token change.
      const prevBlob = await fs.readFile(locations.accountBlobPath(account.id), "utf8").catch(() => null);
      if (prevBlob) {
        await storage.writeTextAtomic(
          path.join(locations.backupsDir(), `auth-before-sync-${crypto.randomUUID()}.json.${credentialFileExtension()}`),
          prevBlob
        ).catch(() => {});
        await storage.pruneAuthBackups().catch(() => {});
      }
    }

    await vault.saveAccountAuth(account.id, current.content);
    if (activeChanged) {
      account.lastSwitchedAt = now;
      quotaCache.localDataCache.invalidate();
      quotaCache.macQuotaCache.invalidate();
      quotaCache.quotaDesktopBridge.reset();
    }
    identities.markAccountAuthSnapshot(account, current, current.content, now, { trustedLogin: identities.hasNewLoginSnapshot(account, current) });
    account.lastSyncedAt = now;
    index.activeAccountId = account.id;
    clearReauthCheck(account.id);
    return { value: true };
  });
}

function clearReauthCheck(accountId) {
  const timer = reauthCheckTimers.get(accountId);
  if (timer) clearTimeout(timer);
  reauthCheckTimers.delete(accountId);
}

function scheduleReauthCheck(accountId, expectedFingerprint, expectedLastRefresh) {
  clearReauthCheck(accountId);
  const timer = setTimeout(async () => {
    reauthCheckTimers.delete(accountId);
    try {
      const changed = await indexStore.runAccountOperation(() => indexStore.mutateIndex(async (index) => {
        const account = index.accounts.find((item) => item.id === accountId);
        if (!account || index.activeAccountId !== accountId) return { value: false, write: false };

        let current;
        try {
          current = await vault.readCurrentAuth();
        } catch (error) {
          // Transient file-lock or mid-write read errors must not falsely flag needsReauth.
          if (error?.code === "EBUSY" || error?.code === "EACCES" || error?.code === "EPERM") {
            return { value: false, write: false };
          }
          current = null;
        }
        if (current) {
          const currentKey = identities.identityKey(current.identity);
          const accountKey = identities.identityKey(account.identity ?? {});
          if (currentKey && accountKey && currentKey === accountKey) {
            const nextFp = identities.fingerprint(current.content);
            if (nextFp === account.authFingerprint && identities.authLastRefresh(current.parsed) === account.lastRefresh) {
              return { value: false, write: false };
            }
            const now = new Date().toISOString();
            await vault.saveAccountAuth(account.id, current.content);
            identities.markAccountAuthSnapshot(account, current, current.content, now, { trustedLogin: identities.hasNewLoginSnapshot(account, current) });
            account.lastSyncedAt = now;
            return { value: true };
          }
        }

        const unchanged =
          account.authFingerprint === expectedFingerprint && account.lastRefresh === expectedLastRefresh;
        if (!unchanged) return { value: false, write: false };
        account.needsReauth = true;
        account.reauthReason = "切换后 Codex 未写回可用的新凭证，请重试切换或重新登录。";
        account.reauthMarkedAt = new Date().toISOString();
        return { value: true };
      }));
      if (changed) { notifications.broadcastStateChanged(); if (!platform.isMac) subscriptions.getSubscriptions().checkAll().catch(() => {}); }
    } catch {
      // Reauth checks are best-effort and should not interrupt the app.
    }
    checkActiveAuthRevocation({ force: true }).catch(() => {});
  }, 45000);
  timer.unref?.();
  reauthCheckTimers.set(accountId, timer);
}

async function fileSignature(filePath) {
  try {
    const stat = await fs.stat(filePath);
    return `${stat.mtimeMs}:${stat.size}`;
  } catch {
    return "-";
  }
}

// Codex logs a permanent refresh failure (for example `token_revoked`) when the
// live sign-in is revoked, but auth.json keeps a JWT whose `exp` still looks
// valid. Mark the active account so the UI asks for a new official sign-in.
// Read-only: never rewrites auth.json or refreshes tokens.
async function checkActiveAuthRevocation({ force = false } = {}) {
  const dbPath = locations.logsDbPath();
  if (!(await storage.pathExists(dbPath))) return false;
  const signature = [await fileSignature(locations.authPath()), await fileSignature(dbPath), await fileSignature(locations.logsDbWalPath())].join("|");
  if (!force && signature === authRevocationSignature) return false;
  authRevocationSignature = signature;

  let current, authStat;
  try {
    current = await vault.readCurrentAuth();
    authStat = await fs.stat(locations.authPath());
  } catch {
    return false;
  }
  const currentKey = identities.identityKey(current.identity);
  if (!currentKey) return false;

  let revoked;
  try {
    // Only failures logged after the current auth.json was written apply to it.
    revoked = readAuthRevocation({ dbPath, sinceMs: authStat.mtimeMs });
  } catch {
    return false; // A locked or unreadable log never marks an account.
  }
  if (!revoked) return false;

  const changed = await indexStore.mutateIndex(async (index) => {
    const account = index.accounts.find((item) => identities.identityKey(item.identity ?? {}) === currentKey);
    if (!account || account.needsReauth) return { value: false, write: false };
    const latest = await fs.readFile(locations.authPath(), "utf8").catch(() => null);
    if (latest !== current.content) return { value: false, write: false };
    account.needsReauth = true;
    account.reauthReason = AUTH_REVOKED_REASON;
    account.reauthMarkedAt = new Date(revoked.at).toISOString();
    return { value: true };
  });
  if (changed) {
    quotaCache.localDataCache.invalidate();
    notifications.broadcastStateChanged();
  }
  return changed === true;
}

function startAuthRevocationPolling() {
  if (authRevocationInterval) return;
  const poll = () => { if (!runtime.isQuitting) checkActiveAuthRevocation().catch(() => {}); };
  authRevocationInterval = setInterval(poll, AUTH_REVOCATION_POLL_MS);
  authRevocationInterval.unref?.();
  poll();
}

function scheduleAuthSync() {
  if (runtime.isQuitting) return;
  if (authSyncTimer) clearTimeout(authSyncTimer);
  authSyncTimer = setTimeout(async () => {
    authSyncTimer = null;
    if (authSyncInFlight) {
      authSyncPending = true;
      return;
    }
    authSyncInFlight = true;
    try {
      do {
        authSyncPending = false;
        try {
          const changed = await syncCurrentAuthToStoredAccount();
          if (changed) { notifications.broadcastStateChanged(); if (!platform.isMac) subscriptions.getSubscriptions().checkAll().catch(() => {}); }
        } catch {
          // The auth file can be temporarily missing or half-written while Codex updates it.
        }
      } while (authSyncPending && !runtime.isQuitting);
    } finally {
      authSyncInFlight = false;
    }
  }, 500);
}

function shouldSyncAuthFile(filename) {
  if (!filename) return true;
  const lower = String(filename).toLowerCase();
  if (lower.includes(".auth.json.tmp-")) return false;
  return lower.includes("auth");
}

async function startAuthWatcher() {
  if (authWatcher || runtime.isQuitting) return;
  try {
    await fs.mkdir(locations.codexDir(), { recursive: true, mode: 0o700 });
    authWatcher = fsSync.watch(locations.codexDir(), { persistent: false }, (_event, filename) => {
      if (shouldSyncAuthFile(filename)) {
        scheduleAuthSync();
      }
    });
    authWatcher.on("error", () => {
      try { authWatcher?.close(); } catch { /* ignore */ }
      authWatcher = null;
    });
  } catch {
    authWatcher = null;
  }
  // Poll even when the OS refuses a file watcher or the directory is recreated.
  if (!authSyncInterval && !runtime.isQuitting) {
    scheduleAuthSync();
    authSyncInterval = setInterval(scheduleAuthSync, 10000);
    authSyncInterval.unref?.();
  }
}

function dispose() {
  if (authSyncTimer) clearTimeout(authSyncTimer);
  if (authSyncInterval) clearInterval(authSyncInterval);
  if (authWatcher) authWatcher.close();
  if (authRevocationInterval) clearInterval(authRevocationInterval);
  for (const timer of reauthCheckTimers.values()) clearTimeout(timer);
  reauthCheckTimers.clear();
}

module.exports = {
  clearReauthCheck,
  scheduleReauthCheck,
  checkActiveAuthRevocation,
  startAuthRevocationPolling,
  scheduleAuthSync,
  startAuthWatcher,
  dispose,
};
