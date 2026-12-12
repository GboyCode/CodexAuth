const { app, Menu, dialog } = require("electron");
const authMonitor = require("./main/auth-watcher");
const platform = require("./main/config");
const storage = require("./main/files");
const ipc = require("./main/ipc");
const accountSessions = require("./main/login");
const navigation = require("./main/navigation");
const quotaRefresh = require("./main/quota-refresh");
const preferences = require("./main/preferences");
const recoveryService = require("./main/recovery");
const runtime = require("./main/runtime");
const settingsService = require("./main/settings");
const quotaSnapshots = require("./main/snapshots");
const subscriptions = require("./main/subscriptions");
const statusTray = require("./main/tray");
const updates = require("./main/updates");
const vault = require("./main/vault");
const watchers = require("./main/quota-watchers");
const widgetController = require("./main/widget");
const windowManager = require("./main/windows");

let loginQuitPending = false;
let onlineQuitReady = false;

const hasSingleInstanceLock = app.requestSingleInstanceLock();

let startupReady = false;
let pendingWindow = null;

if (!hasSingleInstanceLock) {
  app.quit();
} else {
  app.on("second-instance", (_event, argv) => {
    if (!startupReady) {
      pendingWindow = preferences.hasStartupArg(argv) ? "widget" : "main";
      return;
    }
    if (preferences.hasStartupArg(argv)) {
      windowManager.showWidgetWindow();
      return;
    }
    windowManager.showMainWindow();
  });
}

if (hasSingleInstanceLock) {
  app.whenReady().then(async () => {
    app.setName(platform.APP_NAME);
    if (platform.isMac) app.setActivationPolicy("accessory");
    if (platform.isWindows) {
      app.setAppUserModelId(platform.APP_ID);
    }
    if (platform.isMac && typeof Menu.buildFromTemplate === "function") {
      Menu.setApplicationMenu(Menu.buildFromTemplate([
        { role: "appMenu" },
        { role: "editMenu" },
      ]));
    } else {
      Menu.setApplicationMenu(null);
    }
    await storage.ensureStoreDirs();
    await accountSessions.cleanupLoginSessions();
    await vault.switchTransaction().recover({
      acceptExternal: async names => {
        const result = await dialog.showMessageBox({
          type: "warning", title: "CodexAuth",
          message: "上次切换中断，部分文件已被其他程序修改。",
          detail: names.join(", ") + "\n保留外部修改并继续启动，会将加密恢复记录归档到账号存储目录。请核对当前登录账号。",
          buttons: ["取消启动", "保留修改并继续"], defaultId: 0, cancelId: 0,
        });
        return result.response === 1;
      },
    });
    await vault.recoverStoreIfNeeded();
    await storage.ensureCodexFileCredentialStore();
    const settings = await settingsService.syncLaunchAtLoginFromSettings();
    await vault.migratePlaintextBackups();
    await storage.cleanupStoreArtifacts();
    await vault.hydrateStoredAccountMetadata();
    await quotaSnapshots.cleanupMismatchedQuotaSnapshots();
    ipc.registerIpc();
    navigation.installNetworkGuards();
    statusTray.createTray();
    startupReady = true;
    if (platform.isMac && !pendingWindow && preferences.wasOpenedFromLoginItem()) {
      // Login startup creates the status item only, without a renderer/window.
    } else if (pendingWindow === "widget" || (!pendingWindow && preferences.shouldStartWithWidgetOnly(settings))) {
      windowManager.showWidgetWindow();
    } else {
      windowManager.createWindow();
    }
    pendingWindow = null;
    await authMonitor.startAuthWatcher();
    await watchers.startLocalLogWatcher();
    await watchers.startSessionsWatcher();
    await watchers.startSessionsPolling();
    subscriptions.startSubscriptionPolling();
    quotaRefresh.startTokenKeepAlive();
    quotaRefresh.configureAutoQuotaRefresher();
    authMonitor.startAuthRevocationPolling();
    await recoveryService.startAutoRecovery();
    updates.scheduleStartupUpdateCheck();

    app.on("activate", () => {
      windowManager.showMainWindow();
    });
  }).catch((error) => {
    console.error("CodexAuth initialization failed:", error);
    dialog.showErrorBox("CodexAuth 启动失败", error.code === "SWITCH_RECOVERY" ? error.message : "初始化未完成，请重新打开 CodexAuth。已保存的账号不会因此被清空。");
    app.quit();
  });
}

app.on("window-all-closed", () => {
  if (runtime.isQuitting && process.platform !== "darwin") app.quit();
});

app.on("before-quit", (event) => {
  const hasOnlineWork = typeof runtime.onlineAccounts?.hasPendingWork === "function" ? runtime.onlineAccounts.hasPendingWork() : Boolean(runtime.onlineAccounts);
  if (!onlineQuitReady && (runtime.accountLogin?.isBusy() || hasOnlineWork)) {
    event.preventDefault();
    if (!loginQuitPending) {
      loginQuitPending = true;
      runtime.autoRecovery?.configure(false, null);
      (async () => {
        await runtime.accountLogin?.shutdown();
        await runtime.onlineAccounts?.shutdown();
        onlineQuitReady = true;
        app.quit();
      })().catch(() => {
        loginQuitPending = false;
        runtime.isQuitting = false;
        runtime.onlineAccounts?.resume();
        recoveryService.configureAutoRecovery();
        dialog.showErrorBox("凭据尚未保存", "新的登录凭据尚未成功保存，已暂缓退出。请检查磁盘空间与文件权限后重试，避免丢失续期结果。");
      });
    }
    return;
  }
  runtime.isQuitting = true;
  statusTray.dispose();
  updates.dispose();
  subscriptions.dispose();
  quotaRefresh.dispose();
  vault.dispose();
  widgetController.dispose();
  authMonitor.dispose();
  watchers.dispose();
  recoveryService.dispose();
});
