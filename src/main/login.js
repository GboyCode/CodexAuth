const { shell } = require("electron");
const crypto = require("node:crypto");
const fs = require("node:fs/promises");
const path = require("node:path");
const { createAccountLogin, cleanupLoginHomes } = require("../account-login");
const { credentialFileExtension } = require("../platform-support");
const storage = require("./files");
const identities = require("./identity");
const notifications = require("./notifications");
const locations = require("./paths");
const runtime = require("./runtime");
const appState = require("./app-state");
const indexStore = require("./account-store");
const vault = require("./vault");

async function importCurrentAccount(displayName) {
  return indexStore.runAccountOperation(() => importCurrentAccountLocked(displayName));
}

function loginSessionsRoot() { return path.join(locations.storeRoot(), "login-sessions"); }

async function cleanupLoginSessions() { await cleanupLoginHomes(loginSessionsRoot()); }

function getAccountLogin() {
  if (!runtime.accountLogin) runtime.accountLogin = createAccountLogin({ root: loginSessionsRoot(),
    importAccount: saveLoggedInAccount, openExternal: (url) => shell.openExternal(url),
    onChange: () => notifications.broadcastStateChanged(),
  });
  return runtime.accountLogin;
}

async function saveLoggedInAccount(content, displayName) {
  const auth = { ...identities.validateAuthJson(content), content };
  const key = identities.identityKey(auth.identity);
  return indexStore.runAccountOperation(async () => {
    let rollback = null;
    try { return await indexStore.mutateIndex(async (index) => {
    let current = null;
    try { current = await vault.readCurrentAuth(); } catch (error) { if (error.code !== "ENOENT") throw error; }
    let account = index.accounts.find((item) => identities.identityKey(item.identity) === key);
    const alreadyActive = current && identities.identityKey(current.identity) === key;
    // A second login to the active identity must not roll back its live token.
    const saved = alreadyActive ? current : auth;
    const now = new Date().toISOString();
    const previous = account ? await fs.readFile(locations.accountBlobPath(account.id), "utf8") : null;
    if (previous) await storage.writeTextAtomic(path.join(locations.backupsDir(), `auth-before-login-${crypto.randomUUID()}.json.${credentialFileExtension()}`), previous);
    if (!account) {
      account = identities.createAccountRecord(saved, identities.safeAccountName(displayName, saved.identity), now);
      account.lastSwitchedAt = null;
      index.accounts.push(account);
      identities.ensureUniqueAccountInstallationIds(index, current ? identities.identityKey(current.identity) : null, await identities.readCodexInstallationId());
    } else {
      identities.markAccountAuthSnapshot(account, saved, saved.content, now, { trustedLogin: !alreadyActive });
      if (displayName) account.displayName = identities.safeAccountName(displayName, saved.identity);
      if (!identities.normalizeInstallationId(account.installationId)) {
        identities.ensureUniqueAccountInstallationIds(index, current ? identities.identityKey(current.identity) : null, await identities.readCodexInstallationId());
      }
    }
    rollback = { id: account.id, previous };
    await vault.saveAccountAuth(account.id, saved.content);
    account.lastSyncedAt = now;
    index.deletedIdentityKeys = (index.deletedIdentityKeys ?? []).filter((item) => item !== key);
    // Do not change activeAccountId, lastSwitchedAt or the real auth/config.
    return { value: { alreadyActive: !!alreadyActive, accountId: account.id } };
    }); } catch (error) {
      if (rollback) {
        if (rollback.previous === null) await fs.rm(locations.accountBlobPath(rollback.id), { force: true });
        else await storage.writeTextAtomic(locations.accountBlobPath(rollback.id), rollback.previous);
      }
      throw error;
    }
  });
}

async function importCurrentAccountLocked(displayName) {
  const auth = await vault.readCurrentAuth();
  const now = new Date().toISOString();
  const name = identities.safeAccountName(displayName, auth.identity);
  const key = identities.identityKey(auth.identity);
  await indexStore.mutateIndex(async (index) => {
    index.deletedIdentityKeys = (index.deletedIdentityKeys ?? []).filter((item) => item !== key);
    let account = index.accounts.find((item) => identities.identityKey(item.identity ?? {}) === key);
    if (!account) {
      const diskInstallationId = await identities.readCodexInstallationId();
      const usedIds = new Set(index.accounts.map((item) => identities.normalizeInstallationId(item.installationId)).filter(Boolean));
      const installationId = diskInstallationId && !usedIds.has(diskInstallationId) ? diskInstallationId : undefined;
      account = identities.createAccountRecord(auth, name, now, { installationId });
      index.accounts.push(account);
    } else {
      account.displayName = name;
      identities.markAccountAuthSnapshot(account, auth, auth.content, now, { trustedLogin: true });
    }
    identities.ensureUniqueAccountInstallationIds(index, key, await identities.readCodexInstallationId());

    await vault.saveAccountAuth(account.id, auth.content);
    account.lastSyncedAt = now;
    index.activeAccountId = account.id;
  });
  return appState.currentState();
}

module.exports = {
  importCurrentAccount,
  cleanupLoginSessions,
  getAccountLogin,
};
