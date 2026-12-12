const { app, BrowserWindow, shell } = require("electron");
const { createUpdateChecker } = require("../github-updates");
const dialogs = require("./dialogs");
const runtime = require("./runtime");
const views = require("./views");

let updateChecker = null;
let updateDialogPending = false;
let updateCheckRequested = false;

let timer = null;

function dispose() {
  if (timer) clearTimeout(timer);
  timer = null;
}

function scheduleStartupUpdateCheck() {
  if (timer) return;
  timer = setTimeout(() => {
    timer = null;
    if (!runtime.isQuitting) checkForUpdates(null, { automatic: true }).catch(() => {});
  }, 3000);
  timer.unref?.();
}

async function checkForUpdates(event, { automatic = false } = {}) {
  if (automatic && updateCheckRequested) return { ok: true, skipped: true };
  if (updateDialogPending) return { ok: true, busy: true };
  const parent = automatic
    ? [views.mainWindow, views.widgetWindow].find((win) => win && !win.isDestroyed() && win.isVisible())
    : BrowserWindow.fromWebContents(event.sender);
  if (automatic && (runtime.isQuitting || !parent)) return { ok: true, skipped: true };
  updateCheckRequested = true;
  updateDialogPending = true;
  const show = (options) => dialogs.showAppMessageBox(parent, options);
  let prompted = false;
  try {
    updateChecker ??= createUpdateChecker({ currentVersion: app.getVersion() });
    const result = await updateChecker.check();
    const newer = result.comparison > 0;
    if (automatic && (!newer || runtime.isQuitting || parent.isDestroyed() || !parent.isVisible())) {
      return { ok: true, latestVersion: result.latestVersion, comparison: result.comparison };
    }
    const canDownload = newer && result.installer;
    const buttons = canDownload ? [runtime.t("下载更新"), runtime.t("更新说明"), runtime.t("稍后")] : newer ? [runtime.t("查看发布页"), runtime.t("关闭")] : [runtime.t("知道了")];
    const detail = [runtime.t("当前 v{0}{1}", result.currentVersion, result.comparison < 0 ? runtime.t(" · 正式版 v{0}", result.latestVersion) : "")];
    if (newer && !canDownload) detail.push(runtime.t("暂无适用于本机的安装包。"));
    prompted = true;
    const choice = await show({ type: "info", title: runtime.t("CodexAuth 更新"),
      message: newer ? runtime.t("发现新版本 v{0}", result.latestVersion) : result.comparison === 0 ? runtime.t("已是最新版本") : runtime.t("暂无更新"),
      detail: detail.join("\n"), buttons, defaultId: automatic ? buttons.length - 1 : 0,
      primaryId: 0, cancelId: buttons.length - 1, noLink: true });
    if (canDownload && choice.response === 0) await shell.openExternal(result.installer.url);
    else if (newer && choice.response === (canDownload ? 1 : 0)) await shell.openExternal(result.releaseUrl);
    return { ok: true, latestVersion: result.latestVersion, comparison: result.comparison };
  } catch (error) {
    if (!automatic || prompted) {
      await show({ type: "warning", title: runtime.t("CodexAuth 更新"), message: runtime.t("暂时无法检查更新"),
        detail: error.message, buttons: [runtime.t("关闭")], noLink: true });
    }
    return { ok: false };
  } finally { updateDialogPending = false; }
}

module.exports = {
  scheduleStartupUpdateCheck,
  checkForUpdates,
  dispose,
};
