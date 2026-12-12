const { app, BrowserWindow, screen, systemPreferences } = require("electron");
const path = require("node:path");
const { createMacTrayPanel } = require("../mac-tray-panel");
const { normalizeCountdownPosition, countdownBounds } = require("../recovery-countdown");
const platform = require("./config");
const geometry = require("./widget-geometry");
const navigation = require("./navigation");
const locations = require("./paths");
const preferences = require("./preferences");
const runtime = require("./runtime");
const indexStore = require("./account-store");
const views = require("./views");
const widgetController = require("./widget");

function showMainWindow() {
  views.macTrayPanel?.hide();
  if (platform.isMac) app.focus({ steal: true });
  if (!views.mainWindow || views.mainWindow.isDestroyed()) {
    createWindow();
  }
  if (views.mainWindow.isMinimized()) views.mainWindow.restore();
  views.mainWindow.show();
  views.mainWindow.focus();
}

function getMacTrayPanel() {
  views.macTrayPanel ??= createMacTrayPanel({
    BrowserWindow, screen, tray: views.tray, hardenWindow: navigation.hardenWindowNavigation,
    prefersReducedMotion: () => systemPreferences.getAnimationSettings().prefersReducedMotion,
    activate: () => app.focus({ steal: true }),
  });
  return views.macTrayPanel;
}

function showWidgetWindow() {
  if (platform.isMac) {
    getMacTrayPanel().show().catch(error => console.error("Menu bar panel failed:", error));
    return;
  }
  if (!views.widgetWindow || views.widgetWindow.isDestroyed()) {
    widgetController.createWidgetWindow();
  }
  views.widgetWindow.show();
  widgetController.expandWidgetDock();
  views.widgetWindow.focus();
}

function hideWidgetWindow() {
  views.macTrayPanel?.hide();
  if (views.widgetWindow && !views.widgetWindow.isDestroyed()) {
    widgetController.clearWidgetDockTimers();
    views.widgetWindow.hide();
  }
}

function toggleWidgetWindow() {
  if (platform.isMac) {
    Promise.resolve(getMacTrayPanel().toggle()).catch(error => console.error("Menu bar panel failed:", error));
    return;
  }
  if (views.widgetWindow && !views.widgetWindow.isDestroyed() && views.widgetWindow.isVisible()) {
    hideWidgetWindow();
    return;
  }
  showWidgetWindow();
}

function createWindow() {
  if (views.mainWindow && !views.mainWindow.isDestroyed()) return views.mainWindow;
  views.mainWindow = new BrowserWindow({
    width: 1040,
    height: 720,
    minWidth: 860,
    minHeight: 620,
    title: platform.APP_NAME,
    icon: locations.appIconPath(),
    backgroundColor: "#f5f5f5",
    ...(platform.isWindows ? {
      titleBarStyle: "hidden",
      titleBarOverlay: { color: "#f5f5f5", symbolColor: "#18181b", height: 32 },
    } : {}),
    webPreferences: {
      preload: path.join(__dirname, "..", "preload.js"),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      webSecurity: true,
    },
  });

  navigation.hardenWindowNavigation(views.mainWindow);
  views.mainWindow.setMenuBarVisibility(false);
  views.mainWindow.on("close", (event) => {
    if (runtime.isQuitting) return;
    event.preventDefault();
    views.mainWindow.hide();
  });
  views.mainWindow.loadFile(path.join(__dirname, "..", "ui", "index.html"));
  return views.mainWindow;
}

function createRecoveryCountdownWindow() {
  const anchor = (platform.isMac ? views.tray?.getBounds() : widgetController.currentWidgetBoundsForPersistence())
    ?? widgetController.clampWidgetBoundsToDisplay(geometry.normalizeWidgetBounds(runtime.settings?.widgetBounds));
  const saved = normalizeCountdownPosition(runtime.settings?.recoveryCountdownPosition);
  const area = screen.getDisplayMatching(saved ? { ...saved, width: 320, height: 112 } : anchor).workArea;
  const win = new BrowserWindow({
    ...countdownBounds(anchor, area, saved),
    title: runtime.t("CodexAuth 自动切换确认"), icon: locations.appIconPath(), show: false,
    frame: false, movable: true, resizable: false, maximizable: false, minimizable: false,
    alwaysOnTop: true, skipTaskbar: true, transparent: true, backgroundColor: "#00000000",
    webPreferences: { preload: path.join(__dirname, "..", "recovery-countdown-preload.js"), contextIsolation: true,
      nodeIntegration: false, sandbox: true, webSecurity: true, backgroundThrottling: false },
  });
  if (platform.isMac) win.setVisibleOnAllWorkspaces(true, { visibleOnFullScreen: true });
  views.recoveryCountdownWindow = win;
  let position = null, saveTimer = null;
  const savePosition = () => {
    saveTimer = null;
    const latest = position;
    if (!latest) return;
    indexStore.mutateIndex(async (index) => {
      index.settings = preferences.normalizeSettings({ ...index.settings, recoveryCountdownPosition: latest });
      return {};
    }).catch(() => {});
  };
  win.on("move", () => {
    position = normalizeCountdownPosition(win.getBounds());
    runtime.settings = preferences.normalizeSettings({ ...(runtime.settings ?? preferences.defaultSettings()), recoveryCountdownPosition: position });
    if (saveTimer) clearTimeout(saveTimer);
    saveTimer = setTimeout(savePosition, 350);
  });
  // Capture coordinates while the window is alive, then flush even when the
  // countdown destroys it immediately after a drag or cancellation.
  win.on("closed", () => {
    if (views.recoveryCountdownWindow === win) views.recoveryCountdownWindow = null;
    if (saveTimer) { clearTimeout(saveTimer); savePosition(); }
  });
  navigation.hardenWindowNavigation(win);
  win.loadFile(path.join(__dirname, "..", "ui", "recovery-countdown.html")).catch(() => {
    if (!win.isDestroyed()) win.destroy();
  });
  return win;
}

module.exports = {
  showMainWindow,
  showWidgetWindow,
  hideWidgetWindow,
  toggleWidgetWindow,
  createWindow,
  createRecoveryCountdownWindow,
};
