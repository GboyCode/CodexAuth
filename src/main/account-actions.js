const fs = require("node:fs/promises");
const { optionalText } = require("../accounts/transaction");
const { prepareProjectChanges, snapshotSource } = require("../accounts/switch");
const authMonitor = require("./auth-watcher");
const quotaCache = require("./quota-cache");
const storage = require("./files");
const identities = require("./identity");
const accountSessions = require("./login");
const notifications = require("./notifications");
const locations = require("./paths");
const codexProcesses = require("./codex-processes");
const runtime = require("./runtime");
const appState = require("./app-state");
const indexStore = require("./account-store");
const commands = require("./commands");
const vault = require("./vault");

async function switchAccount(accountId, options = {}) {
  const invalidated = runtime.autoRecovery?.invalidate();
  return indexStore.runAccountOperation(async () => { await invalidated; return switchAccountLocked(accountId, options); });
}

async function switchAccountLocked(accountId, options = {}) {
  quotaCache.localDataCache.invalidate();
  quotaCache.macQuotaCache.invalidate();
  quotaCache.quotaDesktopBridge.reset();
  // Validate the destination before closing the desktop or touching auth.json.
  const before = await indexStore.readIndex();
  const candidate = before.accounts.find((account) => account.id === accountId);
  if (!candidate) throw new Error("Account not found.");
  const candidateContent = await vault.loadAccountAuth(accountId);
  const candidateAuth = identities.validateAuthJson(candidateContent);
  if (identities.identityKey(candidateAuth.identity) !== identities.identityKey(candidate.identity)) throw new Error("保存的凭证与账号不一致，请重新登录后保存。");
  let recoveryBundle;
  if (options.beforeMacQuit) {
    const { pid, bundle } = await options.beforeMacQuit();
    if (!options.allowed()) throw new Error("自动恢复已关闭。");
    try { process.kill(pid, "SIGTERM"); } catch (error) { if (error?.code !== "ESRCH") throw error; }
    recoveryBundle = bundle;
    await codexProcesses.waitForMacCodexExit();
  } else if (options.restartCodex === true) {
    if (await codexProcesses.stopCodexApp({ confirmConflicts: options.confirmConflicts }) === false) return { canceled: true };
  } else {
    await codexProcesses.assertCodexStopped();
  }
  if (options.allowed && !options.allowed()) throw new Error("登录操作已改变，已取消自动切换。");
  await storage.ensureCodexFileCredentialStore();
  let reauthCheck = null;
  const transaction = vault.switchTransaction();
  await indexStore.mutateIndex(async (index) => {
    const target = index.accounts.find(account => account.id === accountId);
    if (!target || identities.identityKey(target.identity) !== identities.identityKey(candidateAuth.identity)) {
      throw new Error("保存的凭证与账号不一致，请重新登录后保存。");
    }
    const source = await snapshotSource(index, {
      file: locations.authPath(), validate: identities.validateAuthJson, key: identities.identityKey,
      save: vault.saveAccountAuth, backup: vault.backupCurrentAuth,
      mark: (account, current) => {
        const now = new Date().toISOString();
        identities.markAccountAuthSnapshot(account, current, current.content, now, { trustedLogin: identities.hasNewLoginSnapshot(account, current) });
        account.lastSyncedAt = now;
      },
    });
    const previousId = await optionalText(locations.installationIdPath());
    identities.ensureUniqueAccountInstallationIds(index, source.identity ? identities.identityKey(source.identity) : null, previousId);
    const changes = await prepareProjectChanges(locations.codexDir(), source.identity, target.identity, vault.backupCodexProjectState);
    const content = source.matchedId === target.id ? source.content : candidateContent;
    changes.push(
      { name: "auth.json", before: source.content, after: content, replace: vault.atomicWriteAuth },
      { name: "installation_id", before: previousId, after: target.installationId, replace: vault.atomicWriteInstallationId },
    );
    await transaction.apply(index, changes, () => {
      if (options.allowed && !options.allowed()) throw new Error("登录操作已改变，已取消自动切换。");
    });
    Object.assign(target, identities.authTokenStatus(identities.validateAuthJson(content).parsed));
    target.lastSwitchedAt = target.updatedAt = new Date().toISOString();
    index.activeAccountId = target.id;
    reauthCheck = { accountId: target.id, fingerprint: target.authFingerprint, lastRefresh: target.lastRefresh ?? null };
  }, transaction);

  if (reauthCheck) {
    authMonitor.scheduleReauthCheck(reauthCheck.accountId, reauthCheck.fingerprint, reauthCheck.lastRefresh);
  }

  let restartError = null;
  if (options.restartCodex === true) {
    try {
      if (recoveryBundle) {
        try { await options.openMacThread(); }
        catch { await commands.runProcess("/usr/bin/open", ["-a", recoveryBundle]); }
      }
      else await codexProcesses.startCodexApp();
    } catch (error) {
      restartError = error;
    }
  }

  const nextState = await appState.currentState();
  if (restartError) {
    notifications.broadcastStateChanged();
    throw Object.assign(new Error(`账号已切换，但重启 Codex 失败：${restartError.message}`), { switched: true, cause: restartError });
  }
  return nextState;
}

async function isAccountCurrentlyActive(index, account) {
  if (!account) return false;
  if (index.activeAccountId === account.id) return true;
  try {
    const current = await vault.readCurrentAuth();
    const currentKey = identities.identityKey(current.identity);
    const targetKey = identities.identityKey(account.identity ?? {});
    return !!currentKey && !!targetKey && currentKey === targetKey;
  } catch {
    return false;
  }
}

async function startAccountReauth(accountId) {
  const preview = await indexStore.readIndex();
  const target = preview.accounts.find((account) => account.id === accountId);
  const activeHint = target ? await isAccountCurrentlyActive(preview, target) : false;
  const invalidated = activeHint ? runtime.autoRecovery?.invalidate() : null;
  return indexStore.runAccountOperation(async () => {
    await invalidated;
    return startAccountReauthLocked(accountId);
  });
}

async function startAccountReauthLocked(accountId) {
  const before = await indexStore.readIndex();
  const target = before.accounts.find((account) => account.id === accountId);
  if (!target) throw new Error("Account not found.");
  const active = await isAccountCurrentlyActive(before, target);
  if (!active) {
    const login = accountSessions.getAccountLogin();
    if (login.isBusy()) throw new Error("已有正在进行的官方登录，请先完成或取消后再试。");
    login.start("", { reauthAccountId: target.id, reauthLabel: target.displayName || target.identity?.email || "" });
    return appState.currentState();
  }
  await runtime.autoRecovery?.invalidate();
  await codexProcesses.stopCodexApp();
  await codexProcesses.assertCodexStopped();
  await storage.ensureCodexFileCredentialStore();
  await indexStore.mutateIndex(async (index) => {
    const account = index.accounts.find((item) => item.id === accountId);
    if (!account) throw new Error("Account not found.");
    authMonitor.clearReauthCheck(account.id);
    if (await storage.pathExists(locations.authPath())) {
      const raw = await fs.readFile(locations.authPath(), "utf8");
      await vault.backupCurrentAuth(raw, "before-reauth");
      await codexProcesses.assertCodexStopped();
      await fs.rm(locations.authPath(), { force: true });
    }
    const now = new Date().toISOString();
    account.needsReauth = true;
    account.reauthReason = "已清除当前本地登录，请在 Codex App 完成官方登录。";
    account.reauthMarkedAt = now;
    account.lastReauthStartedAt = now;
    index.activeAccountId = account.id;
  });
  await codexProcesses.startCodexApp();
  return appState.currentState();
}

async function updateAccount(accountId, patch) {
  await indexStore.mutateIndex(async (index) => {
    const account = index.accounts.find((item) => item.id === accountId);
    if (!account) throw new Error("Account not found.");
    if (typeof patch?.displayName === "string" && patch.displayName.trim()) {
      account.displayName = patch.displayName.trim();
      account.updatedAt = new Date().toISOString();
      return {};
    }
    return { write: false };
  });
  return appState.currentState();
}

async function reorderAccounts(accountIds) {
  if (!Array.isArray(accountIds)) throw new Error("Invalid account order.");
  await indexStore.mutateIndex(async (index) => {
    const currentIds = index.accounts.map((account) => account.id);
    const nextIds = accountIds.map((accountId) => String(accountId));
    if (
      nextIds.length !== currentIds.length ||
      new Set(nextIds).size !== nextIds.length ||
      currentIds.some((accountId) => !nextIds.includes(accountId))
    ) {
      throw new Error("Account list changed. Refresh and try again.");
    }
    if (currentIds.every((accountId, indexPosition) => accountId === nextIds[indexPosition])) {
      return { write: false };
    }
    const accountsById = new Map(index.accounts.map((account) => [account.id, account]));
    index.accounts = nextIds.map((accountId) => accountsById.get(accountId));
    return {};
  });
  return appState.currentState();
}

async function deleteAccount(accountId) {
  const invalidated = runtime.autoRecovery?.invalidate();
  return indexStore.runAccountOperation(async () => { await invalidated; return deleteAccountLocked(accountId); });
}

async function deleteAccountLocked(accountId) {
  const before = await indexStore.readIndex();
  const targetAccount = before.accounts.find((item) => item.id === accountId);
  if (!targetAccount) throw new Error("Account not found.");
  const targetDeletedKey = identities.identityKey(targetAccount.identity ?? {});
  let needsStop = false;
  if (targetDeletedKey) {
    try {
      const current = await vault.readCurrentAuth();
      if (current && identities.identityKey(current.identity) === targetDeletedKey) needsStop = true;
    } catch { /* Missing/invalid login. */ }
  }
  if (needsStop) {
    await codexProcesses.stopCodexApp();
    await codexProcesses.assertCodexStopped();
  }
  const result = await indexStore.mutateIndex(async (index) => {
    const account = index.accounts.find((item) => item.id === accountId);
    if (!account) throw new Error("Account not found.");

    let removedCurrentAuth = false;
    const deletedKey = identities.identityKey(account.identity ?? {});
    if (deletedKey) {
      let current;
      try { current = await vault.readCurrentAuth(); } catch { /* Missing/invalid login. */ }
      if (current && identities.identityKey(current.identity) === deletedKey) {
        if (!needsStop) {
          throw new Error("当前登录已改变，已取消删除。");
        }
        await codexProcesses.assertCodexStopped();
        await vault.backupCurrentAuth(current.content, "before-delete-account");
        await codexProcesses.assertCodexStopped();
        await fs.rm(locations.authPath(), { force: true });
        removedCurrentAuth = true;
      } else if (needsStop) {
        throw new Error("当前登录已改变，已取消删除。");
      }
    }

    authMonitor.clearReauthCheck(account.id);
    if (deletedKey) {
      index.deletedIdentityKeys = Array.from(new Set([...(index.deletedIdentityKeys ?? []), deletedKey]));
    }
    index.accounts = index.accounts.filter((item) => item.id !== accountId);
    if (index.activeAccountId === accountId) index.activeAccountId = null;
    await fs.rm(locations.accountBlobPath(accountId), { force: true });
    return { value: { removedCurrentAuth } };
  });
  if (result?.removedCurrentAuth) {
    await codexProcesses.startCodexApp();
  }
  return appState.currentState();
}

async function restartCodexAppQueued() {
  const invalidated = runtime.autoRecovery?.invalidate();
  return indexStore.runAccountOperation(async () => { await invalidated; return codexProcesses.restartCodexApp(); });
}

module.exports = {
  switchAccount,
  switchAccountLocked,
  startAccountReauth,
  updateAccount,
  reorderAccounts,
  deleteAccount,
  restartCodexAppQueued,
};
