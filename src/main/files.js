const crypto = require("node:crypto");
const fs = require("node:fs/promises");
const path = require("node:path");
const { fileCredentialStoreConfig } = require("../codex-config");
const { isEncryptedCredentialBackup } = require("../platform-support");
const platform = require("./config");
const locations = require("./paths");
const commands = require("./commands");

const ATOMIC_TEMP_MAX_AGE_MS = 60 * 60 * 1000;
const AUTH_BACKUP_RETENTION_COUNT = 60;

async function ensureStoreDirs() {
  await fs.mkdir(locations.accountsDir(), { recursive: true, mode: 0o700 });
  await fs.mkdir(locations.backupsDir(), { recursive: true, mode: 0o700 });
}

async function pruneAuthBackups() {
  let entries;
  try {
    entries = await fs.readdir(locations.backupsDir(), { withFileTypes: true });
  } catch {
    return { removedFiles: 0, removedBytes: 0 };
  }

  const backups = [];
  for (const entry of entries) {
    if (!entry.isFile() || !isEncryptedCredentialBackup(entry.name)) continue;
    const filePath = path.join(locations.backupsDir(), entry.name);
    try {
      const stat = await fs.stat(filePath);
      backups.push({ filePath, size: stat.size, mtimeMs: stat.mtimeMs });
    } catch {
      // A concurrent cleanup may have already removed the file.
    }
  }

  backups.sort((a, b) => b.mtimeMs - a.mtimeMs);
  let removedFiles = 0;
  let removedBytes = 0;
  for (const backup of backups.slice(AUTH_BACKUP_RETENTION_COUNT)) {
    try {
      await fs.rm(backup.filePath, { force: true });
      removedFiles += 1;
      removedBytes += backup.size;
    } catch {
      // Retention cleanup is best-effort and must not block account switching.
    }
  }
  return { removedFiles, removedBytes };
}

async function cleanupStoreArtifacts() {
  const cutoffMs = Date.now() - ATOMIC_TEMP_MAX_AGE_MS;
  let entries;
  try {
    entries = await fs.readdir(locations.storeRoot(), { withFileTypes: true });
  } catch {
    entries = [];
  }

  let removedFiles = 0;
  let removedBytes = 0;
  for (const entry of entries) {
    if (
      !entry.isFile() ||
      !/^(?:accounts\.json|local-token-ledger\.json)\.tmp-[0-9a-f-]+$/i.test(entry.name)
    ) {
      continue;
    }
    const filePath = path.join(locations.storeRoot(), entry.name);
    try {
      const stat = await fs.stat(filePath);
      if (stat.mtimeMs > cutoffMs) continue;
      await fs.rm(filePath, { force: true });
      removedFiles += 1;
      removedBytes += stat.size;
    } catch {
      // Stale temporary files are harmless if a cleanup race occurs.
    }
  }

  const backupCleanup = await pruneAuthBackups();
  return {
    removedFiles: removedFiles + backupCleanup.removedFiles,
    removedBytes: removedBytes + backupCleanup.removedBytes,
  };
}

async function pathExists(filePath) {
  try {
    await fs.access(filePath);
    return true;
  } catch {
    return false;
  }
}

async function readJson(filePath, fallback) {
  try {
    const raw = await fs.readFile(filePath, "utf8");
    return JSON.parse(raw);
  } catch (error) {
    if (error.code === "ENOENT") {
      return fallback;
    }
    throw error;
  }
}

async function renameWithRetry(temp, target) {
  const maxAttempts = platform.isWindows ? 5 : 1;
  for (let attempt = 1; attempt <= maxAttempts; attempt++) {
    try {
      await fs.rename(temp, target);
      return;
    } catch (error) {
      if (!platform.isWindows || attempt === maxAttempts || !["EPERM", "EBUSY", "EACCES"].includes(error?.code)) {
        throw error;
      }
      await commands.wait(attempt * 40);
    }
  }
}

async function writeFileDurable(temp, content) {
  const handle = await fs.open(temp, "w", 0o600);
  try {
    await handle.writeFile(content, "utf8");
    await handle.sync();
  } finally {
    await handle.close();
  }
}

async function writeJsonAtomic(filePath, value, options = {}) {
  await fs.mkdir(path.dirname(filePath), { recursive: true, mode: 0o700 });
  const temp = `${filePath}.tmp-${crypto.randomUUID()}`;
  const content = `${options.pretty === false ? JSON.stringify(value) : JSON.stringify(value, null, 2)}\n`;
  try {
    await writeFileDurable(temp, content);
    await renameWithRetry(temp, filePath);
  } finally {
    await fs.rm(temp, { force: true }).catch(() => {});
  }
}

async function writeTextAtomic(filePath, content) {
  await fs.mkdir(path.dirname(filePath), { recursive: true, mode: 0o700 });
  const temp = `${filePath}.tmp-${crypto.randomUUID()}`;
  try {
    await writeFileDurable(temp, content);
    await renameWithRetry(temp, filePath);
  } finally {
    await fs.rm(temp, { force: true }).catch(() => {});
  }
}

async function ensureCodexFileCredentialStore() {
  const configFile = locations.codexConfigPath();
  let current = "";
  let existed = true;
  try {
    current = await fs.readFile(configFile, "utf8");
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    existed = false;
  }

  const next = fileCredentialStoreConfig(current);
  if (!next.changed) return { changed: false, path: configFile };

  await fs.mkdir(locations.codexDir(), { recursive: true });
  if (existed) {
    const stamp = new Date().toISOString().replace(/[:.]/g, "-");
    await fs.copyFile(configFile, `${configFile}.codexauth-backup-${stamp}`);
  }
  await writeTextAtomic(configFile, next.content);
  return { changed: true, path: configFile };
}

module.exports = {
  ensureStoreDirs,
  pruneAuthBackups,
  cleanupStoreArtifacts,
  pathExists,
  readJson,
  renameWithRetry,
  writeFileDurable,
  writeJsonAtomic,
  writeTextAtomic,
  ensureCodexFileCredentialStore,
};
