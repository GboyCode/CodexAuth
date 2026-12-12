const { BrowserWindow, ipcMain, screen } = require("electron");
const { createMessageDialogs } = require("../message-dialog");
const { normalizeLanguage } = require("../ui/i18n");
const accountActions = require("./account-actions");
const navigation = require("./navigation");
const notifications = require("./notifications");
const locations = require("./paths");
const codexProcesses = require("./codex-processes");
const runtime = require("./runtime");
const views = require("./views");

let messageDialogs = null;

async function confirmConflicts(parent, processes) {
  const answer = await showAppMessageBox(parent, {
    type: "warning", title: runtime.t("Codex 进程冲突"), message: runtime.t("后台进程阻止了账号切换"),
    detail: [codexProcesses.codexProcessDetails(processes),
      runtime.t("结束这些进程会中断它们正在执行的任务。取消将保留当前账号和 Codex 窗口。")].join("\n\n"),
    buttons: [runtime.t("取消"), runtime.t("结束进程并切换")], defaultId: 0, cancelId: 0, primaryId: 1,
  });
  return answer.response === 1;
}

async function switchAccountFromUi(event, accountId, options) {
  const parent = BrowserWindow.fromWebContents(event.sender);
  try {
    // Only this user-initiated IPC entry point may offer to terminate a conflict.
    // Renderer arguments never authorize process termination or select its targets.
    const result = await accountActions.switchAccount(accountId, {
      restartCodex: options?.restartCodex === true,
      confirmConflicts: processes => confirmConflicts(parent, processes),
    });
    if (!result.canceled) notifications.broadcastStateChanged();
    return result;
  } catch (error) {
    if (!error.code?.startsWith("CODEX_PROCESS_")) throw error;
    await showAppMessageBox(parent, { type: "warning", title: runtime.t("无法切换账号"),
      message: error.message, detail: codexProcesses.codexProcessDetails(error.processes ?? []), buttons: [runtime.t("知道了")] });
    return { canceled: true };
  }
}

function showAppMessageBox(parent, options) {
  messageDialogs ??= createMessageDialogs({ BrowserWindow, ipcMain, screen,
    hardenWindow: navigation.hardenWindowNavigation, icon: locations.appIconPath() });
  const isMacPanelParent = Boolean(parent && parent === views.macTrayPanel?.getWindow());
  const open = () => messageDialogs.show(parent, { ...options, language: normalizeLanguage(runtime.settings?.language),
    title: runtime.t(options.title), message: runtime.t(options.message), detail: runtime.t(options.detail),
    buttons: (options.buttons ?? ["知道了"]).map((label) => runtime.t(label)),
    compact: parent === views.widgetWindow || isMacPanelParent });
  return isMacPanelParent && typeof views.macTrayPanel?.withModal === "function"
    ? views.macTrayPanel.withModal(open)
    : open();
}

module.exports = {
  confirmConflicts,
  switchAccountFromUi,
  showAppMessageBox,
};
