import { api, t } from "../shared/ui.mjs";
import { renderAccounts, toggleAccountDetails } from "./accounts.mjs";
import { els, state } from "./context.mjs";
import { loadDashboard } from "./dashboard.mjs";
import { showToast, withAction } from "./feedback.mjs";

function positionActionMenu(menu, trigger) {
  const rect = trigger.getBoundingClientRect();
  menu.style.left = `${Math.max(8, Math.min(rect.right - menu.offsetWidth, window.innerWidth - menu.offsetWidth - 8))}px`;
  menu.style.top = `${Math.max(8, Math.min(rect.bottom + 6, window.innerHeight - menu.offsetHeight - 8))}px`;
}

function withMenuAccount(action) {
  const account = state.snapshot?.accounts.find((item) => item.id === state.menuAccountId);
  els.accountMenu.hidePopover();
  if (account) action(account);
}

export function wireAccountActions({ render, refresh }) {
  async function switchToAccount(account, button) {
    await withAction(button, t("切换中"), async () => {
      const snapshot = await api.switchAccount(account.id, {
        restartCodex: els.restartAfterSwitch.checked,
      });
      if (snapshot?.canceled) return;
      render(snapshot);
      if (state.activePage === "usage") await loadDashboard(true);
      showToast(els.restartAfterSwitch.checked ? t("已切换并重启 Codex App") : t("已切换账号"));
    });
  }

  async function reauthAccount(account, button) {
    const confirmText = account.isActive
      ? t("重新登录 {0}？\n\n会备份并清除当前 Codex 登录，然后重启 Codex。", account.displayName)
      : t("重新登录 {0}？\n\n会在浏览器打开官方登录页，完成后自动更新凭证，不会中断当前 Codex。", account.displayName);
    const ok = window.confirm(confirmText);
    if (!ok) return;
    await withAction(button, t("打开中"), async () => {
      const snapshot = await api.reauthAccount(account.id);
      render(snapshot);
      showToast(account.isActive ? t("已打开 Codex 官方登录流程") : t("已在浏览器打开官方登录，当前 Codex 不受影响"));
    });
  }

  async function renameAccount(account) {
    state.pendingRename = account;
    els.renameDialog.returnValue = "";
    els.renameInput.value = account.displayName;
    els.renameDialog.showModal();
    window.setTimeout(() => {
      els.renameInput.focus();
      els.renameInput.select();
    }, 0);
  }

  async function commitRename() {
    const account = state.pendingRename;
    state.pendingRename = null;
    if (!account) return;
    const nextName = els.renameInput.value.trim();
    if (!nextName || nextName === account.displayName) return;
    await withAction(els.renameOk, t("保存中"), async () => {
      const snapshot = await api.updateAccount(account.id, { displayName: nextName });
      render(snapshot);
      showToast(t("已重命名"));
    });
  }

  function confirmDelete(account) {
    state.pendingDelete = account;
    els.confirmTitle.textContent = t("删除账号");
    els.confirmBody.textContent = account.isActive
      ? t("删除 {0} 的本地凭证，并退出当前登录、重启 Codex。再次使用需重新登录。", account.displayName)
      : t("删除 {0} 的本地凭证。再次使用需重新登录。", account.displayName);
    els.confirmDialog.returnValue = "";
    els.confirmDialog.showModal();
    els.confirmDialog.querySelector('[value="cancel"]').focus();
  }

  async function deletePendingAccount() {
    if (!state.pendingDelete) return;
    const account = state.pendingDelete;
    state.pendingDelete = null;
    const snapshot = await api.deleteAccount(account.id);
    render(snapshot);
    showToast(t("已删除本地账号"));
  }

  async function restartAgent() {
    const isGravity = ["gravity", "gravityUsage"].includes(state.activePage) && api.gravityRestart;
    await withAction(els.restartBtn, t("重启中"), async () => {
      if (isGravity) {
        await api.gravityRestart();
        showToast(t("已重启 Antigravity"));
      } else {
        await api.restartCodex();
        showToast(t("已发送重启命令"));
      }
    });
  }

  els.accountList.addEventListener("click", event => {
    const button = event.target.closest("[data-account-action]");
    if (!button || button.disabled) return;
    const id = button.closest(".account-card").dataset.accountId;
    const account = state.snapshot?.accounts.find(item => item.id === id);
    if (!account) return;
    switch (button.dataset.accountAction) {
      case "details":
        toggleAccountDetails(id);
        break;
      case "more":
        state.menuAccountId = id;
        els.accountDetailsBtn.textContent = state.expandedAccountId === id ? t("收起详情") : t("查看详情");
        els.reauthAccountBtn.hidden = account.needsReauth;
        break;
      case "primary":
        if (account.needsReauth) reauthAccount(account, button);
        else if (!account.isActive) switchToAccount(account, button);
        break;
      case "refresh":
        withAction(button, t("查询中…"), async () => {
          const result = await api.checkAccountQuota(id);
          await refresh(true);
          showToast(result.reason);
        });
        break;
    }
  });
  for (const menu of [els.accountMenu, els.transferMenu]) {
    let trigger;
    menu.addEventListener("beforetoggle", (event) => {
      if (event.newState === "open") trigger = document.activeElement;
    });
    menu.addEventListener("toggle", (event) => {
      if (event.newState === "closed" && menu === els.accountMenu && state.accountsRenderDeferred && state.snapshot) renderAccounts(state.snapshot);
      if (event.newState !== "open" || !trigger?.isConnected) return;
      positionActionMenu(menu, trigger);
      menu.querySelector("button:not([hidden])")?.focus();
    });
  }
  els.accountList.addEventListener("scroll", () => {
    if (els.accountMenu.matches(":popover-open")) els.accountMenu.hidePopover();
  });
  els.accountDetailsBtn.addEventListener("click", () => withMenuAccount((account) => {
    toggleAccountDetails(account.id);
    [...els.accountList.children].find((item) => item.dataset.accountId === account.id)?.querySelector(".account-expand-cue")?.focus();
  }));
  els.renameAccountBtn.addEventListener("click", () => withMenuAccount(renameAccount));
  els.reauthAccountBtn.addEventListener("click", () => withMenuAccount((account) => reauthAccount(account, els.reauthAccountBtn)));
  els.deleteAccountBtn.addEventListener("click", () => withMenuAccount(confirmDelete));
  els.restartBtn.addEventListener("click", () => restartAgent());
  els.confirmDialog.addEventListener("close", () => {
    if (els.confirmDialog.returnValue === "ok") {
      deletePendingAccount().catch((error) => showToast(error.message));
    }
  });
  els.renameDialog.addEventListener("close", () => {
    if (els.renameDialog.returnValue === "ok") {
      commitRename().catch((error) => showToast(error.message));
    } else {
      state.pendingRename = null;
    }
  });
  els.renameInput.addEventListener("keydown", (event) => {
    if (event.key !== "Enter") return;
    event.preventDefault();
    els.renameDialog.close("ok");
  });
}
