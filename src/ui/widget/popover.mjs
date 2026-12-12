import { createAccountQuotaMetric } from "../shared/meters.mjs";
import { api, q, t } from "../shared/ui.mjs";
import { els, isMacPanel, showToast, widgetState } from "./context.mjs";
import { setSettingsOpen } from "./controls.mjs";
import { queueAccountListOverflowUpdate } from "./layout.mjs";

let expandedAccountId = null;
let accountPopover = null;
const refreshingAccountQuotas = new Set();

function compactMetric(kind, data) {
  return createAccountQuotaMetric(kind, data, true);
}

function createAccountQuotaDetails(account) {
  const details = document.createElement("div");
  details.className = "account-quota-details";

  const snapshot = account.quotaSnapshot;
  const resets = document.createElement("p");
  resets.className = "account-reset-credits";
  resets.textContent = q.resetCreditsLabel(snapshot?.resetCredits, { compact: true });
  resets.title = q.resetCreditsLabel(snapshot?.resetCredits);
  let resetRow = resets;
  if (isMacPanel && !account.isActive && !account.needsReauth) {
    resetRow = document.createElement("div");
    resetRow.className = "account-quota-line";
    const button = document.createElement("button");
    button.type = "button";
    button.dataset.action = "refresh-quota";
    button.disabled = refreshingAccountQuotas.has(account.id);
    button.textContent = t(button.disabled ? "正在刷新额度…" : "刷新额度");
    resetRow.append(resets, button);
  }
  if (!snapshot) {
    const empty = document.createElement("p");
    empty.className = "account-quota-empty";
    empty.textContent = t("暂无数据");
    details.append(empty, resetRow);
    return details;
  }

  const summary = document.createElement("div");
  summary.className = "account-quota-summary";
  const time = document.createElement("span");
  time.textContent = q.formatSnapshotTime(snapshot.checkedAt);
  const plan = document.createElement("strong");
  plan.textContent = q.formatPlanType(snapshot.planType || account.planType);
  summary.append(time, plan);

  if (account.onlineQuotaStatus?.error) {
    const note = document.createElement("p");
    note.className = "account-quota-empty";
    note.textContent = t("更新失败 · 显示缓存");
    note.title = q.quotaFailureDetail(account.onlineQuotaStatus);
    details.append(note);
  }

  details.append(
    summary,
    resetRow,
    compactMetric("session", snapshot.session),
    compactMetric("weekly", snapshot.weekly),
    ...((snapshot.additional ?? []).flatMap((bucket) => [
      bucket.session ? compactMetric("session", { ...bucket.session, label: bucket.label }) : null,
      bucket.weekly ? compactMetric("weekly", { ...bucket.weekly, label: bucket.label }) : null,
    ]).filter(Boolean))
  );
  return details;
}

export function destroyAccountPopover() {
  accountPopover?.row?.classList.remove("expanded");
  accountPopover?.row?.setAttribute("aria-expanded", "false");
  accountPopover?.element?.remove();
  accountPopover = null;
  expandedAccountId = null;
}

function positionAccountPopover(popover, row) {
  const margin = 12;
  const gap = 8;
  const rect = row.getBoundingClientRect();
  const width = Math.min(window.innerWidth - margin * 2, Math.max(330, window.innerWidth - 48));
  const left = Math.round((window.innerWidth - width) / 2);
  const availableAbove = Math.max(128, rect.top - margin - gap);
  const availableBelow = Math.max(128, window.innerHeight - rect.bottom - margin - gap);

  popover.style.width = `${width}px`;
  popover.style.maxHeight = `${Math.min(340, Math.max(availableAbove, availableBelow))}px`;
  const height = popover.offsetHeight;
  const placeBelow = availableAbove < height && availableBelow > availableAbove;
  popover.style.left = `${left}px`;
  popover.style.top = placeBelow
    ? `${Math.min(window.innerHeight - height - margin, rect.bottom + gap)}px`
    : `${Math.max(margin, rect.top - height - gap)}px`;
}

export function showAccountPopover(account, row) {
  if (expandedAccountId === account.id && accountPopover) {
    destroyAccountPopover();
    return;
  }

  destroyAccountPopover();
  expandedAccountId = account.id;
  row.classList.add("expanded");
  row.setAttribute("aria-expanded", "true");

  const popover = document.createElement("div");
  popover.className = "account-quota-popover";
  popover.append(createAccountQuotaDetails(account));
  document.body.append(popover);
  positionAccountPopover(popover, row);

  accountPopover = { accountId: account.id, element: popover, row };
}

export function updateAccountPopover(snapshot, changedId) {
  if (!accountPopover || (changedId && changedId !== accountPopover.accountId)) return;
  const account = snapshot.accounts.find((item) => item.id === accountPopover.accountId);
  if (!account || !accountPopover.row.isConnected) {
    destroyAccountPopover();
    return;
  }
  const scrollTop = accountPopover.element.scrollTop;
  const details = createAccountQuotaDetails(account);
  const button = accountPopover.element.querySelector("button");
  const next = details.querySelector("button");
  const focused = button && document.activeElement === button;
  accountPopover.element.replaceChildren(details);
  if (focused) next?.focus({ preventScroll: true });
  positionAccountPopover(accountPopover.element, accountPopover.row);
  accountPopover.element.scrollTop = scrollTop;
}

export function wirePopover(refresh) {
  document.addEventListener("click", async event => {
    const button = event.target.closest('[data-action="refresh-quota"]');
    if (!button || !accountPopover?.element.contains(button)) return;
    const id = accountPopover.accountId;
    if (refreshingAccountQuotas.has(id)) return;
    refreshingAccountQuotas.add(id);
    button.disabled = true;
    button.textContent = t("正在刷新额度…");
    try {
      const result = await api.checkAccountQuota(id);
      showToast(result.reason || t("额度已刷新"));
    } catch (error) {
      showToast(error instanceof Error ? error.message : String(error));
    } finally {
      refreshingAccountQuotas.delete(id);
      await refresh(true);
      if (button.isConnected) updateAccountPopover(widgetState.snapshot);
    }
  });
  window.addEventListener("pointerdown", (event) => {
    if (accountPopover && !accountPopover.row.contains(event.target) &&
        !accountPopover.element.contains(event.target)) destroyAccountPopover();
  });
  window.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      const hadOverlay = !els.settingsPanel.hidden || Boolean(accountPopover);
      setSettingsOpen(false);
      destroyAccountPopover();
      if (isMacPanel && !hadOverlay) api.hideWidget().catch(showToast);
    }
  });
  window.addEventListener("resize", () => {
    if (accountPopover) positionAccountPopover(accountPopover.element, accountPopover.row);
    queueAccountListOverflowUpdate();
  });
  els.accountList.addEventListener("scroll", destroyAccountPopover);
}
