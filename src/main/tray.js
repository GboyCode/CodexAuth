const { app, Menu, Tray, nativeImage, screen } = require("electron");
const path = require("node:path");
const { createQuotaIconRenderer, remainingQuota } = require("../mac-tray-quota");
const accountActions = require("./account-actions");
const platform = require("./config");
const dialogs = require("./dialogs");
const identities = require("./identity");
const notifications = require("./notifications");
const locations = require("./paths");
const codexProcesses = require("./codex-processes");
const runtime = require("./runtime");
const settingsService = require("./settings");
const appState = require("./app-state");
const views = require("./views");
const windowManager = require("./windows");

let macTrayMenu = null;
let trayMenuRevision = 0;
let renderMacTrayQuotaIcon;
let lastMacTrayQuotaKey = null;
let lastImageKey = null;

function trayIcon() {
  if (platform.isMac) {
    const icon = nativeImage.createFromPath(path.join(__dirname, "..", "ui", "assets", "codex-trayTemplate.png"));
    icon.setTemplateImage(true);
    return icon;
  }
  const icon = nativeImage.createFromPath(platform.isWindows ? locations.trayIconIcoPath() : locations.appIconPngPath());
  if (!icon.isEmpty() && platform.isWindows) return icon;
  return icon.resize({ width: 16, height: 16 });
}

function identityLabel(accountLike) {
  if (!accountLike) return "未检测到登录";
  return accountLike.email || accountLike.userId || accountLike.subject || "未知账号";
}

function trayMenuItem(label, options = {}) {
  const { active = false, ...item } = options;
  return {
    label: `${active ? "\u25cf" : "\u2007"}  ${label}`,
    ...item,
  };
}

async function rebuildTrayMenu(quotaOnly = false) {
  if (!views.tray || (quotaOnly && !platform.isMac)) return;
  const revision = ++trayMenuRevision;
  let snapshot = null;
  try {
    snapshot = await appState.currentState({ compact: true, currentOnly: quotaOnly && !!macTrayMenu });
  } catch {
    snapshot = null;
  }
  if (revision !== trayMenuRevision || runtime.isQuitting) return;
  const accounts = snapshot?.accounts ?? [];
  const currentLabel = snapshot?.current?.exists ? identityLabel(snapshot.current) : runtime.t("未检测到登录");
  if (platform.isMac) {
    const currentKey = identities.identityKey(snapshot?.current ?? {});
    const account = currentKey && accounts.find(item => identities.identityKey(item) === currentKey);
    updateMacTrayQuota(account, currentLabel);
    if (quotaOnly && macTrayMenu) return;
  }
  const launchAtLogin = snapshot?.settings?.launchAtLogin === true;
  const widgetVisible = views.widgetWindow && !views.widgetWindow.isDestroyed() && views.widgetWindow.isVisible();
  const accountItems = accounts.length
    ? accounts.map((account) =>
        trayMenuItem(account.displayName, {
          active: account.isActive,
          enabled: !account.isActive,
          click: async () => {
            try {
              const result = await accountActions.switchAccount(account.id, {
                restartCodex: snapshot?.settings?.restartAfterSwitch !== false,
                confirmConflicts: processes => dialogs.confirmConflicts(views.mainWindow, processes),
              });
              if (!result?.canceled) notifications.broadcastStateChanged();
            } catch (error) {
              await dialogs.showAppMessageBox(views.mainWindow, {
                type: "warning", title: runtime.t("无法切换账号"),
                message: error?.message || runtime.t("切换账号失败，请重试。"),
                detail: error?.processes?.length ? codexProcesses.codexProcessDetails(error.processes) : "",
                buttons: [runtime.t("知道了")],
              }).catch(() => {});
            }
          },
        })
      )
    : [trayMenuItem(runtime.t("暂无已保存账号"), { enabled: false })];

  const menu = Menu.buildFromTemplate([
      trayMenuItem(platform.APP_NAME, { enabled: false }),
      trayMenuItem(runtime.t("当前：{0}", currentLabel), { enabled: false }),
      { type: "separator" },
      trayMenuItem(runtime.t("打开主窗口"), { click: () => windowManager.showMainWindow() }),
      trayMenuItem(widgetVisible ? runtime.t("隐藏浮窗") : runtime.t("显示浮窗"), {
        visible: !platform.isMac,
        click: () => {
          windowManager.toggleWidgetWindow();
          notifications.requestTrayUpdate().catch(() => {});
        },
      }),
      { type: "separator" },
      trayMenuItem(runtime.t("切换账号并重启"), { submenu: accountItems }),
      trayMenuItem(runtime.t("重启 Codex App"), { click: () => accountActions.restartCodexAppQueued().catch(() => {}) }),
      trayMenuItem(runtime.t("开机自启动"), {
        active: launchAtLogin,
        click: async () => {
          await settingsService.updateSettings({ launchAtLogin: !launchAtLogin });
          notifications.broadcastStateChanged();
        },
      }),
      { type: "separator" },
      trayMenuItem(runtime.t("退出"), {
        click: () => {
          runtime.isQuitting = true;
          app.quit();
        },
      }),
    ]);
  // A native status-item menu consumes left clicks on macOS. Keep it on
  // right click so left click can open our anchored account panel.
  if (platform.isMac) {
    macTrayMenu = menu;
  } else views.tray.setContextMenu(menu);
}

function updateMacTrayQuota(account, currentLabel) {
  const snapshot = account?.quotaSnapshot;
  const session = remainingQuota(snapshot?.session);
  const weekly = remainingQuota(snapshot?.weekly);
  const label = account?.displayName || currentLabel;
  const checkedAt = snapshot?.checkedAt || "";
  const lang = runtime.settings?.language || "zh-CN";
  const cacheKey = `${session}|${weekly}|${label}|${checkedAt}|${lang}`;
  if (cacheKey === lastMacTrayQuotaKey) return;
  lastMacTrayQuotaKey = cacheKey;
  const imageKey = [session, weekly].join("|");
  if (imageKey !== lastImageKey) {
    views.tray.setImage(renderMacTrayQuotaIcon(session, weekly));
    lastImageKey = imageKey;
  }
  const percent = value => value === null ? "—" : `${value}%`;
  const lines = [platform.APP_NAME, label];
  for (const [metricLabel, value] of [[runtime.t("会话额度"), session], [runtime.t("周额度"), weekly]]) {
    lines.push(runtime.t("{0} · 剩余 {1} / 已用 {2}", metricLabel, percent(value), percent(value === null ? null : 100 - value)));
  }
  if (checkedAt) lines.push(runtime.t("快照时间：{0}", new Date(checkedAt).toLocaleString(lang)));
  views.tray.setToolTip(lines.join("\n"));
}

function hidePanel() {
  views.macTrayPanel?.hide();
}

function dispose() {
  notifications.bindTray(null);
  if (platform.isMac) {
    screen.removeListener?.("display-metrics-changed", hidePanel);
    screen.removeListener?.("display-removed", hidePanel);
  }
}

function createTray() {
  if (views.tray) return;
  const logo = trayIcon();
  if (platform.isMac) renderMacTrayQuotaIcon = createQuotaIconRenderer(nativeImage, logo);
  views.tray = new Tray(logo);
  notifications.bindTray(rebuildTrayMenu);
  views.tray.setToolTip(platform.APP_NAME);
  views.tray.on("click", () => windowManager.toggleWidgetWindow());
  if (platform.isMac) {
    views.tray.on("right-click", () => {
      views.macTrayPanel?.hide();
      if (macTrayMenu) views.tray.popUpContextMenu(macTrayMenu);
    });
    screen.on("display-metrics-changed", hidePanel);
    screen.on("display-removed", hidePanel);
  }
  notifications.requestTrayUpdate().catch(() => {});
}

module.exports = {
  createTray,
  dispose,
};
