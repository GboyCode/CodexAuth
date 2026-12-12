const { task } = require("./runtime.cjs");
const runtime = require("../../src/main/runtime");
const actions = require("../../src/main/account-actions");
const processes = require("../../src/main/codex-processes");
function showAppMessageBox(_, opts) {
  return task("message", {
    ...opts,
    title: runtime.t(opts.title),
    message: runtime.t(opts.message),
    detail: runtime.t(opts.detail),
    language: runtime.settings?.language,
    buttons: opts.buttons.map((b) => runtime.t(b)),
  });
}
async function switchFromUi(id, options) {
  try {
    return await actions.switchAccount(id, {
      restartCodex: options?.restartCodex === true,
      confirmConflicts: async (list) =>
        (
          await showAppMessageBox(null, {
            title: "Codex 进程冲突",
            message: "后台进程阻止了账号切换",
            detail:
              processes.codexProcessDetails(list) +
              "\n\n" +
              runtime.t("结束这些进程会中断它们正在执行的任务。取消将保留当前账号和 Codex 窗口。"),
            buttons: ["取消", "结束进程并切换"],
            cancelId: 0,
            primaryId: 1,
          })
        ).response === 1,
    });
  } catch (error) {
    if (!error.code?.startsWith("CODEX_PROCESS_")) throw error;
    await showAppMessageBox(null, {
      title: "无法切换账号",
      message: error.message,
      detail: processes.codexProcessDetails(error.processes ?? []),
      buttons: ["知道了"],
    });
    return { canceled: true };
  }
}
module.exports = { showAppMessageBox, switchFromUi };
