const { safeStorage } = require("electron");
const crypto = require("node:crypto");
const fs = require("node:fs/promises");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { createWindowsDpapiWorker } = require("../windows-dpapi-worker");
const { createSwitchTransaction } = require("../accounts/transaction");
const { recoverAccountIndex } = require("../account-recovery");
const { credentialFileExtension } = require("../platform-support");
const platform = require("./config");
const storage = require("./files");
const identities = require("./identity");
const locations = require("./paths");
const codexProcesses = require("./codex-processes");
const indexStore = require("./account-store");

let windowsDpapiWorker = null;

function switchTransaction() {
  return createSwitchTransaction({
    home: locations.codexDir(),
    journal: path.join(locations.storeRoot(), "switch.pending"),
    encrypt: protectText, decrypt: unprotectText, write: storage.writeTextAtomic,
    stopped: codexProcesses.assertCodexStopped,
    readCommit: async () => (await indexStore.readIndex()).switchCommit,
  });
}

function getWindowsDpapiWorker() {
  if (!windowsDpapiWorker) {
    windowsDpapiWorker = createWindowsDpapiWorker({ spawnProcess: spawn });
  }
  return windowsDpapiWorker;
}

async function protectText(plainText) {
  if (platform.isMac) {
    if (!safeStorage.isEncryptionAvailable()) {
      throw new Error("macOS Keychain encryption is unavailable for the current user.");
    }
    return safeStorage.encryptString(plainText).toString("base64");
  }
  if (!platform.isWindows) {
    throw new Error("Credential storage is supported on Windows and macOS only.");
  }
  return getWindowsDpapiWorker().protect(plainText);
}

async function unprotectText(cipherText) {
  if (platform.isMac) {
    if (!safeStorage.isEncryptionAvailable()) {
      throw new Error("macOS Keychain encryption is unavailable for the current user.");
    }
    return safeStorage.decryptString(Buffer.from(String(cipherText).trim(), "base64"));
  }
  if (!platform.isWindows) {
    throw new Error("Credential storage is supported on Windows and macOS only.");
  }
  return getWindowsDpapiWorker().unprotect(cipherText);
}

async function readCurrentAuth() {
  const currentPath = locations.authPath();
  const content = await fs.readFile(currentPath, "utf8");
  const validation = identities.validateAuthJson(content);
  return { path: currentPath, content, ...validation };
}

async function recoverStoreIfNeeded() {
  return recoverAccountIndex({
    indexPath:locations.indexPath(), accountsDir:locations.accountsDir(), extension:credentialFileExtension(),
    decode:async (encrypted) => {
      const content=await unprotectText(encrypted);
      return {...identities.validateAuthJson(content),content};
    },
    identify:identities.identityKey,
    makeRecord:(auth) => identities.createAccountRecord(auth,identities.safeAccountName("",auth.identity),new Date().toISOString()),
    write:storage.writeJsonAtomic,
  });
}

async function loadAccountAuth(accountId) {
  const encrypted = await fs.readFile(locations.accountBlobPath(accountId), "utf8");
  return unprotectText(encrypted);
}

async function saveAccountAuth(accountId, content) {
  await storage.ensureStoreDirs();
  const encrypted = await protectText(content);
  await storage.writeTextAtomic(locations.accountBlobPath(accountId), `${encrypted}\n`);
  return encrypted;
}

async function backupCurrentAuth(content, reason, { encrypted: preEncrypted = null } = {}) {
  const stamp = new Date().toISOString().replace(/[:.]/g, "-");
  const backupPath = path.join(
    locations.backupsDir(),
    `auth-${reason}-${stamp}.json.${credentialFileExtension()}`
  );
  const encrypted = typeof preEncrypted === "string" && preEncrypted ? preEncrypted : await protectText(content);
  await storage.writeTextAtomic(backupPath, `${encrypted}\n`);
  await storage.pruneAuthBackups();
  return backupPath;
}

async function backupCodexProjectState(content) {
  const stamp = new Date().toISOString().replace(/[:.]/g, "-");
  const extension = credentialFileExtension();
  const filename = `codex-project-state-${stamp}-${crypto.randomUUID()}.${extension}`;
  await storage.writeTextAtomic(path.join(locations.backupsDir(), filename), `${await protectText(content)}\n`);
  // These backups may include local prompts; keep them encrypted and bounded.
  const previous = (await fs.readdir(locations.backupsDir())).filter(name =>
    /^codex-project-state-[0-9TZ-]+-[0-9a-f-]+\.(?:dpapi|keychain)$/.test(name)).sort().reverse();
  for (const name of previous.slice(5)) await fs.rm(path.join(locations.backupsDir(), name), { force: true }).catch(() => {});
}

async function migratePlaintextBackups() {
  await storage.ensureStoreDirs();
  let entries;
  try {
    entries = await fs.readdir(locations.backupsDir(), { withFileTypes: true });
  } catch {
    return;
  }
  for (const entry of entries) {
    if (!entry.isFile() || !entry.name.endsWith(".json")) continue;
    const source = path.join(locations.backupsDir(), entry.name);
    const target = `${source}.${credentialFileExtension()}`;
    try {
      const content = await fs.readFile(source, "utf8");
      const encrypted = await protectText(content);
      await fs.writeFile(target, `${encrypted}\n`, { encoding: "utf8", mode: 0o600 });
      await fs.rm(source, { force: true });
    } catch {
      // Keep the original file if encryption or deletion fails.
    }
  }
}

async function hydrateStoredAccountMetadata() {
  const diskInstallationId = await identities.readCodexInstallationId();
  let currentKey = null;
  try { currentKey = identities.identityKey((await readCurrentAuth()).identity); } catch { /* No active login. */ }
  await indexStore.mutateIndex(async (index) => {
    let changed = identities.ensureUniqueAccountInstallationIds(index, currentKey, diskInstallationId);
    for (const account of index.accounts) {
      try {
        const content = await loadAccountAuth(account.id);
        const auth = identities.validateAuthJson(content);
        const previous = JSON.stringify({
          identity: account.identity ?? null,
          lastRefresh: account.lastRefresh ?? null,
          accessTokenExpiresAt: account.accessTokenExpiresAt ?? null,
          accessTokenExpired: account.accessTokenExpired ?? null,
          authFingerprint: account.authFingerprint ?? null,
          refreshTokenFingerprint: account.refreshTokenFingerprint ?? null,
          refreshTokenRotatedAt: account.refreshTokenRotatedAt ?? null,
        });
        identities.markAccountAuthSnapshot(account, { content, ...auth }, content, account.updatedAt ?? new Date().toISOString());
        const next = JSON.stringify({
          identity: account.identity ?? null,
          lastRefresh: account.lastRefresh ?? null,
          accessTokenExpiresAt: account.accessTokenExpiresAt ?? null,
          accessTokenExpired: account.accessTokenExpired ?? null,
          authFingerprint: account.authFingerprint ?? null,
          refreshTokenFingerprint: account.refreshTokenFingerprint ?? null,
          refreshTokenRotatedAt: account.refreshTokenRotatedAt ?? null,
        });
        if (previous !== next) changed = true;
      } catch {
        // Leave unreadable saved accounts untouched so the UI can still manage them.
      }
    }
    return changed ? {} : { write: false };
  });
}

async function atomicWriteAuth(content) {
  await fs.mkdir(locations.codexDir(), { recursive: true, mode: 0o700 });
  identities.validateAuthJson(content);
  const target = locations.authPath();
  const temp = path.join(locations.codexDir(), `.auth.json.tmp-${crypto.randomUUID()}`);
  try {
    await storage.writeFileDurable(temp, content);
    await storage.renameWithRetry(temp, target);
  } finally {
    await fs.rm(temp, { force: true }).catch(() => {});
  }
}

async function atomicWriteInstallationId(value) {
  const normalized = identities.normalizeInstallationId(value);
  if (!normalized) throw new Error("Invalid installation_id.");
  await fs.mkdir(locations.codexDir(), { recursive: true, mode: 0o700 });
  const target = locations.installationIdPath();
  const temp = path.join(locations.codexDir(), `.installation_id.tmp-${crypto.randomUUID()}`);
  try {
    await storage.writeFileDurable(temp, normalized);
    await storage.renameWithRetry(temp, target);
  } finally {
    await fs.rm(temp, { force: true }).catch(() => {});
  }
}

function dispose() {
  windowsDpapiWorker?.close();
}

module.exports = {
  switchTransaction,
  readCurrentAuth,
  recoverStoreIfNeeded,
  loadAccountAuth,
  saveAccountAuth,
  backupCurrentAuth,
  backupCodexProjectState,
  migratePlaintextBackups,
  hydrateStoredAccountMetadata,
  atomicWriteAuth,
  atomicWriteInstallationId,
  dispose,
};
