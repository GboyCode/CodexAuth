const { app, ipcMain } = require("electron");
const { DEFAULT_STALE_AGE_MS } = require("../quota/auto-refresh");
const accountActions = require("./account-actions");
const platform = require("./config");
const dashboardService = require("./dashboard");
const dialogs = require("./dialogs");
const accountSessions = require("./login");
const navigation = require("./navigation");
const notifications = require("./notifications");
const quotaRefresh = require("./quota-refresh");
const transfers = require("./portable");
const quotaActions = require("./quota-actions");
const runtime = require("./runtime");
const settingsService = require("./settings");
const appState = require("./app-state");
const indexStore = require("./account-store");
const updates = require("./updates");
const views = require("./views");
const widgetController = require("./widget");
const windowManager = require("./windows");

function registerIpc() {
  ipcMain.handle("account:check-quota", (_event, accountId) => quotaActions.checkAccountQuota(accountId));
  ipcMain.handle("account:login-start", (_event, label) => indexStore.runAccountOperation(() => accountSessions.getAccountLogin().start(label)));
  ipcMain.handle("account:login-cancel", () => accountSessions.getAccountLogin().cancel());
  ipcMain.handle("account:login-open", () => accountSessions.getAccountLogin().reopen());
  ipcMain.handle("recovery-countdown:ready", (event) => runtime.recoveryCountdown?.ready(event.sender) ?? null);
  ipcMain.handle("recovery-countdown:cancel", (event) => runtime.recoveryCountdown?.cancel(event.sender) ?? false);
  ipcMain.handle("app:version", () => app.getVersion());
  ipcMain.handle("app:open-link", (_event, link) => navigation.openAppLink(link));
  ipcMain.handle("updates:check", (event) => updates.checkForUpdates(event));
  ipcMain.handle("diagnostics:get", async () => (await appState.currentState()).diagnostics);
  ipcMain.handle("state:get", () => appState.currentState());
  ipcMain.handle("account:export-portable", (_event, password, scope = "current") => {
    if (scope === "current") return transfers.exportCurrentCredentials(password);
    if (scope === "all") return transfers.exportAllCredentials(password);
    throw new Error("请选择导出当前或导出全部。");
  });
  ipcMain.handle("account:select-portable", () => transfers.selectPortableCredentials());
  ipcMain.handle("account:cancel-portable", (_event, selectionId) => transfers.cancelPortableImport(selectionId));
  ipcMain.handle("account:import-portable", async (_event, password, selectionId) => {
    const result = await transfers.importPortableCredentials(password, selectionId);
    if (!result.canceled) notifications.broadcastStateChanged();
    return result;
  });
  ipcMain.handle("account:import-current", async (_event, displayName) => {
    const result = await accountSessions.importCurrentAccount(displayName);
    notifications.broadcastStateChanged();
    return result;
  });
  ipcMain.handle("account:switch", dialogs.switchAccountFromUi);
  ipcMain.handle("account:reorder", async (_event, accountIds) => {
    const result = await accountActions.reorderAccounts(accountIds);
    notifications.broadcastStateChanged();
    return result;
  });
  ipcMain.handle("account:reauth", async (_event, accountId) => {
    const result = await accountActions.startAccountReauth(accountId);
    notifications.broadcastStateChanged();
    return result;
  });
  ipcMain.handle("account:update", async (_event, accountId, patch) => {
    const result = await accountActions.updateAccount(accountId, patch);
    notifications.broadcastStateChanged();
    return result;
  });
  ipcMain.handle("account:delete", async (_event, accountId) => {
    const result = await accountActions.deleteAccount(accountId);
    notifications.broadcastStateChanged();
    return result;
  });
  ipcMain.handle("settings:update", async (_event, patch) => {
    const result = await settingsService.updateSettings(patch);
    notifications.broadcastStateChanged();
    return result;
  });
  ipcMain.handle("codex:restart", () => accountActions.restartCodexAppQueued());
  ipcMain.handle("quota:get", (_event, options) => dashboardService.getQuota(options));
  ipcMain.handle("quota:refresh-stale", () => {
    if (runtime.settings?.autoRefreshQuota === false) return { ran: false, refreshed: 0 };
    return quotaRefresh.getAutoQuotaRefresher().runNow({ maxAgeMs: DEFAULT_STALE_AGE_MS, reason: "usage-page" });
  });
  ipcMain.handle("dashboard:get", () => dashboardService.getDashboard());
  ipcMain.handle("dashboard:all-accounts", () => dashboardService.getAllAccountsQuotaSummary());
  ipcMain.handle("dashboard:all-usage", () => ({ available: false }));
  ipcMain.handle("path:open", (_event, targetPath) => navigation.openPath(targetPath));
  ipcMain.handle("window:show-main", () => {
    windowManager.showMainWindow();
    return { ok: true };
  });
  ipcMain.handle("window:show-widget", () => {
    windowManager.showWidgetWindow();
    return { ok: true };
  });
  ipcMain.handle("window:hide-widget", () => {
    windowManager.hideWidgetWindow();
    return { ok: true };
  });
  ipcMain.handle("window:toggle-widget", () => {
    windowManager.toggleWidgetWindow();
    return { ok: true };
  });
  ipcMain.handle("window:resize-widget", (_event, accountCount) => widgetController.resizeWidgetForAccounts(accountCount));
  ipcMain.handle("window:fit-mac-panel", (event, height) => {
    if (!platform.isMac || event.sender !== views.macTrayPanel?.getWindow()?.webContents) return;
    return views.macTrayPanel.fitHeight(height);
  });
  ipcMain.handle("window:get-widget-topmost", () => ({ ok: true, pinned: widgetController.widgetAlwaysOnTop }));
  ipcMain.handle("window:set-widget-topmost", (_event, pinned) => widgetController.setWidgetTopmost(pinned));
  ipcMain.handle("window:resize-widget-start", (_event, edge) => widgetController.startWidgetResize(edge));
  ipcMain.handle("window:resize-widget-update", () => widgetController.updateWidgetResize());
  ipcMain.handle("window:resize-widget-end", () => widgetController.finishWidgetResize());
  ipcMain.handle("window:collapse-widget-dock", () => widgetController.collapseWidgetToDock());
  ipcMain.handle("window:widget-pointer-enter", () => widgetController.handleWidgetPointerEnter());
  ipcMain.handle("window:widget-pointer-leave", () => widgetController.handleWidgetPointerLeave());
}

module.exports = {
  registerIpc,
};
