import { api, t } from "../shared/ui.mjs";
import { state } from "./context.mjs";

// Keep the result visible until the user explicitly dismisses it.
export async function clearLocalAccount(account, confirmAccount, render, refresh) {
  const active = account.isActive === true;
  const label = [account.displayName, account.email, account.userId].filter(Boolean);
  const name = [...new Set(label)].join(" · ");
  const warning = t("若凭证已泄露，请立即在 ChatGPT 安全设置中退出所有设备。本机清除不能撤销外部副本或远程登录。");
  const impact = active
    ? t("将关闭 Codex，正在运行的任务可能中断。请先保存工作。以下文件将被删除，客户端不会自动重启。\n{0}", state.snapshot.authPath)
    : t("这是备用账号。当前账号的 auth.json 不会被删除，Codex 将保持运行。");
  const scope = t("将移除本机账号记录、加密凭证和可识别的备份，不创建新备份。不会删除云端账号、项目、会话或你导出的文件。");
  if (!await confirmAccount("清除本机账号？", [name, impact, scope, warning].join("\n\n"), "下一步", true)) return;

  const dialog = document.getElementById("purgeDialog");
  const title = document.getElementById("purgeTitle");
  const body = document.getElementById("purgeBody");
  const challenge = document.getElementById("purgeChallenge");
  const input = document.getElementById("purgeInput");
  const cancel = document.getElementById("purgeCancel");
  const commit = document.getElementById("purgeCommit");
  const phrase = t("确认清除");
  dialog.classList.remove("purge-success");
  title.textContent = t("最后确认，清除后无法撤销");
  body.textContent = [name, impact, warning].join("\n\n");
  document.getElementById("purgeLabel").textContent = t("请输入“{0}”以继续", phrase);
  challenge.hidden = false;
  input.value = "";
  input.disabled = false;
  commit.hidden = false;
  commit.disabled = true;
  cancel.disabled = false;
  cancel.textContent = t("取消");
  const ready = () => input.value === phrase;
  input.oninput = () => { commit.disabled = !ready(); };
  cancel.onclick = () => dialog.close();
  dialog.oncancel = event => { if (cancel.disabled) event.preventDefault(); };
  dialog.onclose = () => {
    input.value = "";
    commit.onclick = input.oninput = null;
    body.textContent = "";
  };
  commit.onclick = async () => {
    if (!dialog.open || commit.disabled || !ready()) return;
    cancel.disabled = commit.disabled = input.disabled = true;
    challenge.hidden = true;
    commit.hidden = true;
    title.textContent = t("正在清除本机凭证…");
    try {
      const snapshot = await api.deleteAccount(account.id, { active, confirmation: input.value });
      const report = snapshot.purgeResult;
      render(snapshot);
      dialog.classList.toggle("purge-success", !report.unknown);
      title.textContent = report.unknown ? t("仍有文件无法核实") : t("已清除本机账号");
      const status = active ? t("已删除当前 auth.json。") : t("已保留当前账号的 auth.json。");
      const unknown = report.unknown ? t("有 {0} 个文件无法识别，已保留。请检查账号库和备份目录。", report.unknown) : "";
      body.textContent = [name, status, t("已清理 {0} 份本机凭证或备份。", report.removed), unknown, warning].filter(Boolean).join("\n\n");
    } catch (error) {
      title.textContent = t("清除未完成");
      body.textContent = [name, t(error.message), warning].join("\n\n");
      refresh(true).catch(() => {});
    } finally {
      input.value = "";
      cancel.disabled = false;
      cancel.textContent = t("我知道了");
      cancel.focus();
    }
  };
  dialog.showModal();
  cancel.focus();
}
