const { dialog } = require("electron");
const crypto = require("node:crypto");
const fs = require("node:fs/promises");
const path = require("node:path");
const { encryptPortableCredentials, decryptPortableCredentials, validatePassword, MAX_BUNDLE_BYTES } = require("../portable-credentials");
const { credentialFileExtension } = require("../platform-support");
const dialogs = require("./dialogs");
const storage = require("./files");
const identities = require("./identity");
const locations = require("./paths");
const runtime = require("./runtime");
const appState = require("./app-state");
const indexStore = require("./account-store");
const vault = require("./vault");
const views = require("./views");

async function exportCurrentCredentials(password) {
  validatePassword(password);
  const selected = await dialog.showSaveDialog(views.mainWindow, {
    title: runtime.t("导出当前账号凭证"), defaultPath: `CodexAuth-account-${new Date().toISOString().slice(0, 10)}.codexauth`,
    filters: [{ name: runtime.t("CodexAuth 加密迁移文件"), extensions: ["codexauth"] }],
  });
  if (selected.canceled || !selected.filePath) return { canceled: true };
  const exportPath = selected.filePath.toLowerCase().endsWith(".codexauth") ? selected.filePath : `${selected.filePath}.codexauth`;
  return indexStore.runAccountOperation(async () => {
    const auth = await vault.readCurrentAuth(); // Export the latest refreshed credential, not an old saved copy.
    const index = await indexStore.readIndex();
    const account = index.accounts.find((a) => identities.identityKey(a.identity) === identities.identityKey(auth.identity));
    const encrypted = await encryptPortableCredentials({ auth: auth.content,
      displayName: identities.safeAccountName(account?.displayName, auth.identity).slice(0, 200) }, password);
    await storage.writeTextAtomic(exportPath, encrypted);
    return { canceled: false };
  });
}

async function exportAllCredentials(password) {
  validatePassword(password);
  const selected = await dialog.showOpenDialog(views.mainWindow, {
    title: runtime.t("导出全部账号凭证"), properties: ["openDirectory", "createDirectory"],
  });
  if (selected.canceled || !selected.filePaths?.[0]) return { canceled: true };
  return indexStore.runAccountOperation(async () => {
    const index = await indexStore.readIndex();
    let current = null;
    try { current = await vault.readCurrentAuth(); }
    catch (error) {
      if (error.code !== "ENOENT") throw new Error("无法读取当前登录凭证，请检查登录状态后重试。");
    }
    const currentKey = current ? identities.identityKey(current.identity) : null;
    const accounts = new Map();
    for (const account of index.accounts) {
      const key = identities.identityKey(account.identity);
      if (accounts.has(key)) continue;
      let auth;
      try {
        const content = key === currentKey ? current.content : await vault.loadAccountAuth(account.id);
        auth = { content, ...identities.validateAuthJson(content) };
        if (identities.identityKey(auth.identity) !== key) throw new Error("Identity mismatch");
      } catch {
        throw new Error(`账号“${identities.safeAccountName(account.displayName, account.identity)}”的凭证无法读取，未导出任何账号。请重新保存该账号后重试。`);
      }
      accounts.set(key, { auth: auth.content, displayName: identities.safeAccountName(account.displayName, auth.identity).slice(0, 200) });
    }
    if (current && !accounts.has(currentKey)) {
      accounts.set(currentKey, { auth: current.content, displayName: identities.safeAccountName("", current.identity).slice(0, 200) });
    }
    if (!accounts.size) throw new Error("暂无可导出的账号，请先登录或保存账号。");
    // Finish validation/encryption before creating any output; never write plaintext.
    const files = [];
    for (const payload of accounts.values()) {
      const label = payload.displayName.replace(/[<>:"/\\|?*\x00-\x1f]/g, "_").slice(0, 60).replace(/[. ]+$/, "") || "account";
      files.push({ name: `${String(files.length + 1).padStart(3, "0")}-${label}.codexauth`,
        content: await encryptPortableCredentials(payload, password) });
    }
    const parent = path.resolve(selected.filePaths[0]);
    const folder = await fs.mkdtemp(path.join(parent, `CodexAuth-accounts-${new Date().toISOString().slice(0, 10)}-`));
    try {
      for (const file of files) await storage.writeTextAtomic(path.join(folder, file.name), file.content);
    } catch (error) {
      // Only remove the fresh directory created by this export, never its parent.
      if (path.dirname(path.resolve(folder)) === parent && path.basename(folder).startsWith("CodexAuth-accounts-")) {
        await fs.rm(folder, { recursive: true, force: true });
      }
      throw error;
    }
    return { canceled: false, count: files.length };
  });
}

const MAX_IMPORT_FILES = 100;

let pendingCredentialImport = null;

async function readPortableFile(filename) {
  const handle = await fs.open(filename, "r");
  let encoded;
  try {
    const stat = await handle.stat();
    if (!stat.isFile() || stat.size > MAX_BUNDLE_BYTES) throw new Error("迁移文件过大或格式无效。");
    const buffer = Buffer.alloc(MAX_BUNDLE_BYTES + 1);
    let size = 0;
    while (size < buffer.length) {
      const read = await handle.read(buffer, size, buffer.length - size, size);
      if (!read.bytesRead) break;
      size += read.bytesRead;
    }
    if (size > MAX_BUNDLE_BYTES) throw new Error("迁移文件过大。");
    encoded = buffer.subarray(0, size).toString("utf8");
  } finally { await handle.close(); }
  return encoded;
}

async function selectPortableCredentials() {
  pendingCredentialImport = null;
  const selected = await dialog.showOpenDialog(views.mainWindow, {
    title: runtime.t("选择账号凭证（可多选）"), properties: ["openFile", "multiSelections"],
    filters: [{ name: runtime.t("CodexAuth 加密凭证"), extensions: ["codexauth"] }],
  });
  if (selected.canceled || !selected.filePaths?.length) return { canceled: true };
  const paths = [...new Set(selected.filePaths)];
  if (paths.length > MAX_IMPORT_FILES) throw new Error(`一次最多选择 ${MAX_IMPORT_FILES} 个凭证文件。`);
  const files = [];
  for (const filename of paths) {
    try { files.push({ name: path.basename(filename), encoded: await readPortableFile(filename) }); }
    catch { throw new Error(`无法读取“${path.basename(filename)}”，请选择有效的凭证文件。`); }
  }
  const selectionId = crypto.randomUUID();
  pendingCredentialImport = { selectionId, files };
  return { canceled: false, selectionId, count: files.length, names: files.map((file) => file.name) };
}

function cancelPortableImport(selectionId) {
  if (pendingCredentialImport?.selectionId === selectionId) pendingCredentialImport = null;
}

async function importPortableCredentials(password, selectionId) {
  validatePassword(password);
  const selection = pendingCredentialImport;
  if (!selection || selection.selectionId !== selectionId) throw new Error("请先选择要导入的凭证文件。");
  return indexStore.runAccountOperation(async () => {
    const imports = new Map();
    // Validate the entire batch before touching any saved account.
    for (const file of selection.files) {
      try {
        const payload = await decryptPortableCredentials(file.encoded, password);
        const auth = { content: payload.auth, ...identities.validateAuthJson(payload.auth) };
        const key = identities.identityKey(auth.identity);
        const duplicate = imports.get(key);
        if (duplicate && duplicate.auth.content !== auth.content) throw new Error("同一账号包含不同凭证，请仅选择一份。");
        imports.set(key, { payload, auth, key });
      } catch (error) {
        throw new Error(`“${file.name}”：${error.message} 本批次未导入，请重试密码或重新选择同一密码的文件。`);
      }
    }
    const index = await indexStore.readIndex();
    let currentKey = null;
    try { currentKey = identities.identityKey((await vault.readCurrentAuth()).identity); } catch { /* No active login. */ }
    const skipped = [...imports.keys()].filter((key) => key === currentKey && index.accounts.some((a) => identities.identityKey(a.identity) === key));
    const updates = index.accounts.filter((a) => imports.has(identities.identityKey(a.identity)) && !skipped.includes(identities.identityKey(a.identity)));
    const risks = new Map();
    for (const account of updates) {
      const incoming = imports.get(identities.identityKey(account.identity)).auth;
      const previous = identities.validateAuthJson(await vault.loadAccountAuth(account.id));
      const risk = identities.portableSnapshotRisk(previous.parsed, incoming.parsed);
      if (risk) risks.set(account.id, risk);
    }
    if (updates.length) {
      const confirmation = await dialogs.showAppMessageBox(views.mainWindow, { type: risks.size ? "warning" : "question", title: "更新已保存的账号",
        message: `所选凭证中有 ${updates.length} 个已保存账号，是否更新？`,
        detail: `${risks.size ? `其中 ${risks.size} 个凭证较旧或无法确认新旧，覆盖可能导致登录失效；导入后会标记为需要重新登录，并排除自动切换。\n` : ""}原凭证会先在本机加密备份。当前已登录账号保留本机凭证，不自动切换账号。`,
        buttons: ["取消", "更新凭证"], defaultId: 0, cancelId: 0, primaryId: 1 });
      if (confirmation.response !== 1) return { canceled: true };
    }
    const rollback = [];
    let importedCount = 0;
    try {
      await indexStore.mutateIndex(async (next) => {
        // Recheck after the confirmation; background auth sync may have run.
        let latestCurrentKey = null;
        try { latestCurrentKey = identities.identityKey((await vault.readCurrentAuth()).identity); } catch { /* Logged out. */ }
        for (const { payload, auth, key } of imports.values()) {
          if (key === latestCurrentKey && !skipped.includes(key)) skipped.push(key);
          if (skipped.includes(key)) continue;
          let account = next.accounts.find((a) => identities.identityKey(a.identity) === key);
          const now = new Date().toISOString();
          if (account) {
            const previousAuth = identities.validateAuthJson(await vault.loadAccountAuth(account.id));
            const risk = identities.portableSnapshotRisk(previousAuth.parsed, auth.parsed);
            if (risk && !risks.has(account.id)) throw new Error("账号凭证在确认期间更新，请重新导入。");
            const previous = await fs.readFile(locations.accountBlobPath(account.id), "utf8");
            await storage.writeTextAtomic(path.join(locations.backupsDir(), `auth-before-portable-import-${crypto.randomUUID()}.json.${credentialFileExtension()}`), previous);
            rollback.push({ id: account.id, previous });
            identities.markAccountAuthSnapshot(account, auth, auth.content, now);
            if (risk) {
              account.needsReauth = true;
              account.reauthReason = "导入的凭证较旧或无法确认新旧，请在 Codex 中重新登录后保存。";
              account.reauthMarkedAt = now;
            }
          } else {
            account = identities.createAccountRecord(auth, identities.safeAccountName(payload.displayName, auth.identity), now);
            account.lastSwitchedAt = null;
            next.accounts.push(account);
            rollback.push({ id: account.id, previous: null });
          }
          await vault.saveAccountAuth(account.id, auth.content);
          account.lastSyncedAt = now;
          next.deletedIdentityKeys = (next.deletedIdentityKeys ?? []).filter((item) => item !== key);
          importedCount++;
        }
        if (importedCount > 0) {
          identities.ensureUniqueAccountInstallationIds(next, latestCurrentKey, await identities.readCodexInstallationId());
        }
        return { write: importedCount > 0 };
      });
    } catch (error) {
      for (const item of rollback.reverse()) {
        if (item.previous === null) await fs.rm(locations.accountBlobPath(item.id), { force: true });
        else await storage.writeTextAtomic(locations.accountBlobPath(item.id), item.previous);
      }
      throw new Error("导入写入失败，已恢复原凭证，请重试。");
    }
    cancelPortableImport(selectionId);
    return { canceled: false, importedCount, skippedCount: skipped.length,
      alreadyActive: importedCount === 0 && skipped.length > 0, snapshot: await appState.currentState() };
  });
}

module.exports = {
  exportCurrentCredentials,
  exportAllCredentials,
  selectPortableCredentials,
  cancelPortableImport,
  importPortableCredentials,
};
