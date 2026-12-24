import { renderResume, wireResume } from "../shared/resume.mjs";
import { api, createAccountList, identityLabel, node, q, setText, t } from "../shared/ui.mjs";
import { els, showToast, widgetState } from "./context.mjs";
import { queueAccountListOverflowUpdate } from "./layout.mjs";
import { destroyAccountPopover, showAccountPopover, updateAccountPopover } from "./popover.mjs";
import { suppressAccountClickUntil } from "./reorder.mjs";

let armed;
function disarm() {
  if (!armed) return;
  const { button, timer, label } = armed;
  armed = null;
  window.clearTimeout(timer);
  button.textContent = label;
}

function createRow(id) {
  const row = node("div", "account-row");
  row.dataset.accountId = id;
  row.setAttribute("role", "button");
  row.tabIndex = 0;
  row.setAttribute("aria-expanded", "false");
  const handle = node("span", "account-drag-handle");
  handle.draggable = true;
  handle.setAttribute("aria-hidden", "true");
  handle.textContent = "⠿";
  const label = node("div", "account-label");
  const name = node("strong");
  const meta = node("small");
  label.append(name, meta);
  const actions = node("div", "account-row-actions");
  const button = node("button");
  button.dataset.action = "switch";
  const reauth = node("button");
  reauth.dataset.action = "reauth";
  actions.append(button, reauth);
  row.append(handle, label, actions);

  function update(account) {
    row.setAttribute("aria-current", String(Boolean(account.isActive)));
    row.title = t("点击查看额度");
    handle.title = t("拖动调整账号顺序");
    setText(name, account.displayName);
    setText(meta, account.needsReauth
      ? t("需要重新登录")
      : account.accessTokenExpired
        ? t("切换后自动刷新")
        : account.isActive
          ? account.planType ? t("当前账号 · {0}", q.formatPlanType(account.planType)) : t("当前账号")
          : account.planType ? `${identityLabel(account)} · ${q.formatPlanType(account.planType)}` : identityLabel(account));
    if (!button.hasAttribute("aria-busy")) {
      setText(button, account.isActive ? t("已启用") : t("切换"));
      button.className = account.isActive ? "" : "primary";
      button.disabled = account.isActive;
    }
    if (!reauth.hasAttribute("aria-busy")) {
      if (armed?.button === reauth && !account.isActive) disarm();
      if (armed?.button !== reauth) setText(reauth, account.needsReauth ? t("登录") : t("重登"));
      reauth.className = account.needsReauth ? "primary" : "";
      reauth.disabled = false;
    }
  }
  return { element: row, update };
}

const updateRows = createAccountList(els.accountList, createRow);


export function patchWidgetAccount({ id, patch }) {
  if (updateRows.patch(id, patch)) updateAccountPopover(widgetState.snapshot, id);
}

export function renderAccounts(snapshot) {
  widgetState.snapshot = snapshot;
  renderResume(snapshot);
  updateRows(snapshot.accounts);
  els.accountList.querySelector(".empty")?.remove();
  queueAccountListOverflowUpdate();
  if (!snapshot.accounts.length) {
    destroyAccountPopover();
    const empty = document.createElement("p");
    empty.className = "empty";
    empty.textContent = t("暂无已保存账号");
    els.accountList.append(empty);
    return;
  }
  updateAccountPopover(snapshot);
}

export function wireRows(refresh) {
  const resume = document.getElementById("resumeTasks");
  wireResume(renderAccounts, showToast);
  async function switchAccount(accountId, button) {
    destroyAccountPopover();
    const previous = button.textContent;
    button.setAttribute("aria-busy", "true");
    button.textContent = t("切换中");
    button.disabled = true;
    const restartAfterSwitch = widgetState.snapshot?.settings?.restartAfterSwitch !== false;
    try {
      const options = resume.checked ? { restartCodex: true, resumeTasks: true } : { restartCodex: restartAfterSwitch };
      const result = await api.switchAccount(accountId, options);
      if (result?.canceled) {
        button.textContent = previous;
        button.disabled = false;
        return;
      }
      button.removeAttribute("aria-busy");
      await refresh(true);
      showToast(result?.autoRecovery?.state === "resuming" ? t("已切换账号，正在核对原任务。")
        : options.restartCodex ? t("已切换并重启 Codex") : t("已切换账号"));
    } catch (error) {
      button.textContent = previous;
      button.disabled = false;
      showToast(error instanceof Error ? error.message : String(error));
    } finally {
      button.removeAttribute("aria-busy");
    }
  }

  async function reauthAccount(accountId, button) {
    destroyAccountPopover();
    const active = widgetState.snapshot?.accounts.find(item => item.id === accountId)?.isActive === true;
    if (active && armed?.button !== button) {
      disarm();
      armed = { button, label: button.textContent, timer: window.setTimeout(disarm, 5000) };
      button.textContent = t("确认重登");
      showToast(t("再次点击将清除当前登录并重启 Codex"));
      return;
    }
    disarm();
    const previous = button.textContent;
    button.setAttribute("aria-busy", "true");
    button.textContent = t("打开中");
    button.disabled = true;
    try {
      const result = await api.reauthAccount(accountId, active);
      button.removeAttribute("aria-busy");
      await refresh(true);
      const isolated = result?.accountLogin && ["starting", "waiting", "importing"].includes(result.accountLogin.state);
      showToast(isolated ? t("已在浏览器打开官方登录，当前 Codex 不受影响") : t("已打开 Codex 官方登录流程"));
    } catch (error) {
      button.textContent = previous;
      button.disabled = false;
      showToast(error instanceof Error ? error.message : String(error));
    } finally {
      button.removeAttribute("aria-busy");
    }
  }

  function openDetails(row) {
    const account = widgetState.snapshot.accounts.find(item => item.id === row.dataset.accountId);
    if (account) showAccountPopover(account, row);
  }

  document.addEventListener("click", event => {
    if (armed && !armed.button.contains(event.target)) disarm();
  }, true);
  window.addEventListener("blur", disarm);
  document.addEventListener("visibilitychange", disarm);
  document.addEventListener("keydown", event => { if (event.key === "Escape") disarm(); });
  els.accountList.addEventListener("click", event => {
    const row = event.target.closest(".account-row");
    if (!row || event.target.closest(".account-drag-handle")) return;
    const button = event.target.closest("button");
    if (!button) {
      if (Date.now() >= suppressAccountClickUntil) openDetails(row);
      return;
    }
    event.stopPropagation();
    if (button.disabled) return;
    if (button.dataset.action === "switch") switchAccount(row.dataset.accountId, button);
    if (button.dataset.action === "reauth") reauthAccount(row.dataset.accountId, button);
  });
  els.accountList.addEventListener("keydown", event => {
    if (!event.target.matches(".account-row") || !["Enter", " "].includes(event.key)) return;
    event.preventDefault();
    openDetails(event.target);
  });
}
