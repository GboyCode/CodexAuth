import { createAccountList, identityLabel, node, q, setText, t } from "../shared/ui.mjs";
import { els, state } from "./context.mjs";
import { createAccountQuotaDetails } from "./details.mjs";

export function toggleAccountDetails(accountId) {
  state.expandedAccountId = state.expandedAccountId === accountId ? null : accountId;
  if (state.snapshot) renderAccounts(state.snapshot);
}

function actionButton(action, className) {
  const button = node("button", className);
  button.type = "button";
  button.dataset.accountAction = action;
  return button;
}

function createCard(id) {
  const element = node("article", "account-card");
  element.dataset.accountId = id;
  const main = node("div", "account-main");
  const line = node("div", "account-name-line");
  const name = node("h3", "account-name");
  const pill = node("span", "active-pill");
  line.append(name);
  const meta = node("div", "account-meta");
  const identity = node("span");
  const switched = node("span");
  meta.append(identity, switched);
  main.append(line, meta);
  const preview = node("div", "account-quota-preview");
  const metrics = ["session", "weekly"].map(kind => {
    const metric = node("div");
    const label = node("span");
    const value = node("strong");
    metric.append(label, value);
    preview.append(metric);
    return quota => {
      setText(label, q.windowTitle(kind, quota));
      setText(value, q.formatRemainingText(quota));
      metric.title = q.formatUsedFootnote(quota);
    };
  });
  const actions = node("div", "account-actions");
  const toggle = actionButton("details", "account-expand-cue");
  const primary = actionButton("primary", "account-action primary");
  const more = actionButton("more", "account-action account-more");
  more.setAttribute("popovertarget", "accountMenu");
  actions.append(toggle, more);
  element.append(main, preview, actions);
  let details;

  function update(account) {
    const expanded = state.expandedAccountId === id;
    element.classList.toggle("expanded", expanded);
    setText(name, account.displayName);
    name.title = account.displayName;
    setText(pill, t("当前"));
    if (account.isActive && !pill.parentNode) line.append(pill);
    if (!account.isActive) pill.remove();
    const label = identityLabel(account);
    setText(identity, [account.displayName !== label ? label : "", q.formatPlanType(account.planType)].filter(Boolean).join(" · "));
    identity.title = identity.textContent;
    const quota = account.quotaSnapshot;
    setText(switched, account.needsReauth ? t("需要重新登录")
      : account.onlineQuotaStatus?.error ? quota ? t("更新失败 · 显示缓存") : t("更新失败")
        : q.quotaFreshnessLabel(quota, { compact: true, inline: true }));
    switched.title = account.reauthReason || q.quotaFailureDetail(account.onlineQuotaStatus) || q.quotaFreshnessLabel(quota);
    metrics[0](quota?.session);
    metrics[1](quota?.weekly);
    setText(toggle, expanded ? t("收起") : t("详情"));
    toggle.setAttribute("aria-label", t("{0}：{1}详情", account.displayName, expanded ? t("收起") : t("查看")));
    toggle.setAttribute("aria-expanded", String(expanded));
    if (expanded) toggle.setAttribute("aria-controls", "quota-details-" + id);
    else toggle.removeAttribute("aria-controls");
    if (account.needsReauth || !account.isActive) {
      if (!primary.hasAttribute("aria-busy")) setText(primary, account.needsReauth ? t("重新登录") : t("切换"));
      if (!primary.parentNode) actions.insertBefore(primary, more);
    } else primary.remove();
    setText(more, t("更多"));
    more.setAttribute("aria-label", t("{0}：更多操作", account.displayName));
    if (expanded) {
      const next = createAccountQuotaDetails(account);
      if (details) {
        const check = details.querySelector("button");
        if (check?.disabled) next.querySelector("button")?.replaceWith(check);
        details.replaceWith(next);
      } else element.append(next);
      details = next;
    } else {
      details?.remove();
      details = null;
    }
  }
  return { element, update };
}

const updateList = createAccountList(els.accountList, createCard);

export function patchAccount({ id, patch }) {
  if (els.accountMenu.matches(":popover-open")) {
    state.accountsRenderDeferred = true;
    const account = state.snapshot?.accounts.find(item => item.id === id);
    if (account) Object.assign(account, patch);
    return;
  }
  updateList.patch(id, patch);
}

export function renderAccounts(snapshot) {
  // Background quota events must not dismiss a menu or drop keyboard focus.
  if (els.accountMenu.matches(":popover-open")) {
    state.accountsRenderDeferred = true;
    return;
  }
  state.accountsRenderDeferred = false;
  const previousScrollTop = els.accountList.scrollTop;
  const focused = document.activeElement;
  const focusedAccount = focused?.closest(".account-card")?.dataset.accountId;
  const focusedAction = focused?.dataset.accountAction;

  els.accountList.querySelector(".empty-state")?.remove();
  updateList(snapshot.accounts);
  if (state.expandedAccountId && !snapshot.accounts.some((account) => account.id === state.expandedAccountId)) {
    state.expandedAccountId = null;
  }
  if (!snapshot.accounts.length) {
    const empty = document.createElement("div");
    empty.className = "empty-state";
    const title = document.createElement("p");
    title.textContent = t("还没有保存的账号");
    const add = document.createElement("button");
    add.className = "primary-btn";
    add.textContent = t("添加账号");
    add.addEventListener("click", () => els.addAccountDialog.showModal());
    empty.append(title, add);
    els.accountList.append(empty);
    return;
  }
  if (previousScrollTop > 0) els.accountList.scrollTop = previousScrollTop;
  if (focusedAccount && focusedAction && document.activeElement !== focused) {
    const card = [...els.accountList.children].find((item) => item.dataset.accountId === focusedAccount);
    card?.querySelector(`[data-account-action="${focusedAction}"]`)?.focus({ preventScroll: true });
  }
}
