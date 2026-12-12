// Private policy entry point. Only Rust can deliver messages to this context.
const host = require("./runtime.cjs");
const { native, env } = host;
globalThis.URLSearchParams = class {
  constructor(body) {
    this.body = body;
  }
  toString() {
    return native("form", this.body);
  }
};
globalThis.__dirname = env.appData;
const actions = require("../../src/main/account-actions");
const login = require("../../src/main/login");
const index = require("../../src/main/account-store");
const vault = require("../../src/main/vault");
const files = require("../../src/main/files");
const state = require("../../src/main/app-state");
const portable = require("../../src/main/portable");
const dashboard = require("../../src/main/dashboard");
const settings = require("../../src/main/settings");
const runtime = require("../../src/main/runtime");
const quota = require("../../src/main/quota-refresh");
const quotaActions = require("../../src/main/quota-actions");
const watchers = require("../../src/main/quota-watchers");
const subscriptions = require("../../src/main/subscriptions");
const auth = require("../../src/main/auth-watcher");
const snapshots = require("../../src/main/snapshots");
const recovery = require("../../src/main/recovery");
const updates = require("../../src/main/updates");
const views = require("../../src/main/views");
const platform = require("./platform.cjs");
const dialogs = require("./dialogs.cjs");
const windows = require("./windows.cjs");
const { broadcastStateChanged } = require("./notifications.cjs");
const { DEFAULT_STALE_AGE_MS } = require("../../src/quota/auto-refresh");
const identity = require("../../src/main/identity");
const locations = require("../../src/main/paths");
views.widgetWindow = { isDestroyed: () => false, isVisible: () => native("visible", "widget") };
views.mainWindow = { isDestroyed: () => false, isVisible: () => native("visible", "main") };
async function refreshMenu() {
  const s = await state.currentState({ compact: true });
  const key = identity.identityKey(s.current);
  const a = key && s.accounts.find((x) => identity.identityKey(x) === key);
  native(
    "tray",
    s.accounts.map(({ id, displayName, isActive }) => ({ id, displayName, isActive })),
    a?.quotaSnapshot,
    a?.displayName || s.current.email,
    s.settings,
  );
}
globalThis.refreshMenu = refreshMenu;
async function start() {
  if (!env.verifyOnly) await files.ensureStoreDirs();
  // Preflight every indexed blob before cleanup, synchronization or writes.
  const raw = await files.readJson(locations.indexPath(), null);
  if (env.verifyOnly && raw === null) throw Error("没有已有账号索引。");
  if (raw !== null) {
    if (raw.version !== 1 || !Array.isArray(raw.accounts)) throw Error("无法验证旧版账号索引，已保留原文件。");
    const ids = new Set();
    for (const a of raw.accounts) {
      if (!/^[a-f0-9-]{36}$/i.test(a.id) || ids.has(a.id)) throw Error("账号索引标识无效。");
      ids.add(a.id);
      const content = await vault.loadAccountAuth(a.id);
      const parsed = identity.validateAuthJson(content);
      if (
        !a.identity ||
        !identity.identityKey(parsed.identity) ||
        identity.identityKey(parsed.identity) !== identity.identityKey(a.identity)
      )
        throw Error("凭据与账号身份不一致。");
    }
    native("backup", raw.accounts.length);
  }
  if (env.verifyOnly) return { count: raw?.accounts.length ?? 0 };
  await vault
    .switchTransaction()
    .recover({
      acceptExternal: async (names) =>
        (
          await dialogs.showAppMessageBox(null, {
            title: "CodexAuth",
            message: "上次切换中断，部分文件已被其他程序修改。",
            detail: names.join(", "),
            buttons: ["取消启动", "保留修改并继续"],
            cancelId: 0,
          })
        ).response === 1,
    });
  await vault.recoverStoreIfNeeded();
  await login.cleanupLoginSessions();
  await files.ensureCodexFileCredentialStore();
  await settings.syncLaunchAtLoginFromSettings();
  await vault.migratePlaintextBackups();
  await files.cleanupStoreArtifacts();
  await vault.hydrateStoredAccountMetadata();
  await snapshots.cleanupMismatchedQuotaSnapshots();
  await refreshMenu();
  if (!env.isolated || env.smoke) {
    await auth.startAuthWatcher();
    await watchers.startLocalLogWatcher();
    await watchers.startSessionsWatcher();
    await watchers.startSessionsPolling();
    subscriptions.startSubscriptionPolling();
    quota.startTokenKeepAlive();
    quota.configureAutoQuotaRefresher();
    auth.startAuthRevocationPolling();
    await recovery.startAutoRecovery();
    updates.scheduleStartupUpdateCheck();
  }
  return { settings: runtime.settings };
}
async function shutdown() {
  runtime.autoRecovery?.configure(false, null);
  try {
    await runtime.accountLogin?.shutdown();
    await runtime.onlineAccounts?.shutdown();
  } catch (e) {
    runtime.onlineAccounts?.resume();
    recovery.configureAutoRecovery();
    throw e;
  }
  await index.runAccountOperation(() => index.waitForIndexMutations());
  runtime.isQuitting = true;
  for (const service of [updates, subscriptions, quota, vault, auth, watchers, recovery]) service.dispose();
}
const changed = async (promise) => {
  const result = await promise;
  if (!result?.canceled) broadcastStateChanged();
  return result;
};
const operations = {
  start,
  shutdown,
  refreshMenu,
  "state:get": (compact) => state.currentState({ compact: compact === true }),
  "account:check-quota": quotaActions.checkAccountQuota,
  "account:login-start": (label) => index.runAccountOperation(() => login.getAccountLogin().start(label)),
  "account:login-cancel": () => login.getAccountLogin().cancel(),
  "account:login-open": () => login.getAccountLogin().reopen(),
  "account:export-portable": (p, scope) =>
    scope === "all" ? portable.exportAllCredentials(p) : portable.exportCurrentCredentials(p),
  "account:select-portable": portable.selectPortableCredentials,
  "account:cancel-portable": portable.cancelPortableImport,
  "account:import-portable": (p, id) => changed(portable.importPortableCredentials(p, id)),
  "account:import-current": (name) => changed(login.importCurrentAccount(name)),
  "account:switch": (id, opts) => changed(dialogs.switchFromUi(id, opts)),
  "account:reorder": (ids) => changed(actions.reorderAccounts(ids)),
  "account:reauth": (id) => changed(actions.startAccountReauth(id)),
  "account:update": (id, patch) => changed(actions.updateAccount(id, patch)),
  "account:delete": (id) => changed(actions.deleteAccount(id)),
  "settings:update": (patch) => changed(settings.updateSettings(patch)),
  "codex:restart": actions.restartCodexAppQueued,
  "quota:get": async (options) => {
    const { quota, scope } = await dashboard.getQuota({ force: options?.force === true });
    return { quota, scope: { since: scope.since } };
  },
  "quota:refresh-stale": () =>
    runtime.settings?.autoRefreshQuota === false
      ? { ran: false, refreshed: 0 }
      : quota.getAutoQuotaRefresher().runNow({ maxAgeMs: DEFAULT_STALE_AGE_MS, reason: "usage-page" }),
  "dashboard:all-accounts": dashboard.getAllAccountsQuotaSummary,
  "updates:check": () => updates.checkForUpdates({ sender: views.mainWindow }),
  "recovery-countdown:ready": () => runtime.recoveryCountdown?.ready(windows.sender()) ?? null,
  "recovery-countdown:cancel": () => runtime.recoveryCountdown?.cancel(windows.sender()) ?? false,
  countdownClosed: windows.closed,
  wake: () => platform.powerMonitor.emit("resume"),
  bounds: (patch) =>
    index.mutateIndex(async (i) => {
      Object.assign(i.settings, patch);
    }),
};
globalThis.receive = (raw) => {
  const msg = JSON.parse(raw);
  if (msg.kind === "call") {
    Promise.resolve()
      .then(() => operations[msg.op](...msg.args))
      .then(
        (value) => native("reply", msg.id, { value: value ?? null }),
        (e) =>
          native("reply", msg.id, {
            error: e instanceof SyntaxError ? "本地数据格式无效。" : e.message || "操作失败。",
          }),
      );
  } else host.dispatch(msg);
};
globalThis.tick = host.tick;
globalThis.delay = host.delay;
