import { api, t } from "../shared/ui.mjs";
import { els, state } from "./context.mjs";
import { loadDashboard } from "./dashboard.mjs";
import { showToast, withAction } from "./feedback.mjs";

export function renderAccountLogin(login = {}) {
  const busy = ["starting", "waiting", "importing"].includes(login.state);
  const wasBusy = ["starting", "waiting", "importing"].includes(state.accountLoginState);
  if (wasBusy && login.state === "done") {
    showToast(login.reauthMismatch ? t("登录的是其他账号，原账号仍需重新登录") : t("登录已完成"));
  }
  if (wasBusy && login.state === "cancelled") showToast(t("已取消登录"));
  state.accountLoginState = login.state || "idle";
  els.loginAccountBtn.disabled = busy;
  els.loginAccountBtn.textContent = busy ? t("等待登录完成…") : t("登录新账号");
  els.importBtn.disabled = busy;
  els.accountLoginPanel.hidden = !busy && login.state !== "error";
  const labels = {
    starting: t("正在打开登录页…"),
    waiting: login.reauthLabel ? t("请在浏览器登录 {0}", login.reauthLabel) : t("请在浏览器完成登录"),
    importing: t("正在保存账号…"),
  };
  els.accountLoginStatus.textContent = labels[login.state] || t((login.message || "").replace("登录并添加", "添加账号"));
  if (busy && els.addAccountDialog.open) els.addAccountDialog.close();
  els.copyAccountLoginBtn.hidden = login.state !== "waiting" || login.canOpen !== true;
  els.openAccountLoginBtn.hidden = login.canOpen !== true;
  els.cancelAccountLoginBtn.hidden = login.canCancel !== true;
}

export function wireLogin(render) {
  async function importCurrent() {
    await withAction(els.importBtn, t("保存中"), async () => {
      const snapshot = await api.importCurrent(els.displayNameInput.value);
      els.displayNameInput.value = "";
      render(snapshot);
      els.addAccountDialog.close();
      if (state.activePage === "usage") await loadDashboard();
      showToast(t("已保存当前登录"));
    });
  }

  async function loginAccount() {
    els.loginAccountBtn.disabled = true;
    try {
      const status = await api.loginAccount(els.displayNameInput.value, els.manualBrowser.checked);
      els.displayNameInput.value = "";
      renderAccountLogin(status);
    }
    catch (error) { els.loginAccountBtn.disabled = false; showToast(error.message); }
  }

  els.addAccountBtn.addEventListener("click", () => els.addAccountDialog.showModal());
  els.importBtn.addEventListener("click", () => importCurrent());
  els.loginAccountBtn.addEventListener("click", loginAccount);
  els.cancelAccountLoginBtn.addEventListener("click", async () => {
    try { renderAccountLogin(await api.cancelAccountLogin()); } catch (error) { showToast(error.message); }
  });
  els.copyAccountLoginBtn.addEventListener("click", async () => {
    els.copyAccountLoginBtn.disabled = true;
    try {
      const readLink = async () => {
        const url = await api.getAccountLoginLink();
        if (state.accountLoginState !== "waiting") throw new Error("cancelled");
        return url;
      };
      // Start the clipboard write during the click, before the native IPC round trip.
      if (navigator.clipboard.write && window.ClipboardItem) {
        const data = readLink().then(url => new Blob([url], { type: "text/plain" }));
        await navigator.clipboard.write([new ClipboardItem({ "text/plain": data })]);
      } else {
        await navigator.clipboard.writeText(await readLink());
      }
      showToast(t("登录链接已复制，请在本机浏览器打开"));
    } catch {
      showToast(t("复制失败，请确认登录仍在等待并重试"));
    } finally {
      els.copyAccountLoginBtn.disabled = false;
    }
  });
  els.openAccountLoginBtn.addEventListener("click", async () => {
    try { renderAccountLogin(await api.openAccountLogin()); } catch (error) { showToast(error.message); }
  });
}
