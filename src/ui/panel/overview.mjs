import { readAccountSnapshot } from "../shared/refresh.mjs";
import { createMeter } from "../shared/meters.mjs";
import { api, createAccountList, node, q, setText, t } from "../shared/ui.mjs";
import { createBatchRefresh } from "./batch.mjs";
import { OVERVIEW_PRIVACY_KEY, els, state } from "./context.mjs";
import { flashRefreshState } from "./feedback.mjs";

function renderOverviewPrivacy() {
  const label = state.overviewEmailsHidden ? t("显示邮箱") : t("隐藏邮箱");
  els.overviewPrivacyBtn.title = label;
  els.overviewPrivacyBtn.setAttribute("aria-label", label);
  els.overviewPrivacyBtn.setAttribute("aria-pressed", String(state.overviewEmailsHidden));
  state.overviewNames.forEach(({ element, label }, index) => {
    setText(element, state.overviewEmailsHidden ? t("账号 {0}", index + 1) : label);
  });
}

export function toggleOverviewPrivacy() {
  state.overviewEmailsHidden = !state.overviewEmailsHidden;
  try { window.localStorage?.setItem(OVERVIEW_PRIVACY_KEY, String(state.overviewEmailsHidden)); }
  catch { /* Keep the toggle usable if local preferences cannot be saved. */ }
  renderOverviewPrivacy();
}

export const { refreshAllAccountsQuota, overviewQuotaFailure, isRefreshing } = createBatchRefresh({
  api, els, t, flashRefreshState, renderAllAccountsQuota, q,
  paintOverview: accounts => {
    state.allAccountsRequestId++;
    paintOverview(accounts);
  },
  updateFailure: id => updateGrid.patch(id, {}),
});

function createOverviewCard() {
  const element = node("article", "all-account-card");
  const head = node("div", "all-account-head");
  const name = node("strong");
  const badge = node("span", "plan-badge");
  head.append(name, badge);
  const note = node("p", "all-account-status");
  const session = createMeter("session", { overview: true });
  const weekly = createMeter("weekly", { overview: true });
  const footer = node("div", "all-account-footer");
  const resets = node("span", "all-account-resets");
  const subscription = node("span", "all-account-subscription");
  footer.append(resets, subscription);
  element.append(head, note, session.element, weekly.element, footer);

  function update(account, index) {
    element.classList.toggle("active", Boolean(account.isActive));
    state.overviewNames[index] = { element: name, label: account.displayName };
    setText(badge, q.formatPlanType(account.planType));
    const failure = overviewQuotaFailure(account);
    const quota = account.quotaSnapshot;
    setText(note, [
      account.isActive ? t("当前账号") : "",
      failure ? t("更新失败") : "",
      q.quotaFreshnessLabel(failure && quota ? { ...quota, source: "account-cache" } : quota),
    ].filter(Boolean).join(" · "));
    note.title = failure ? t(failure) : note.textContent;
    session.update(quota?.session);
    weekly.update(quota?.weekly);
    setText(resets, q.resetCreditsLabel(quota?.resetCredits, { compact: true }));
    resets.title = q.resetCreditsLabel(quota?.resetCredits);
    const expiry = q.subscriptionDisplay(account.subscription);
    setText(subscription, expiry.label);
    subscription.title = expiry.title;
  }
  return { element, update };
}

const updateGrid = createAccountList(els.allAccountsGrid, createOverviewCard);
let lastAccounts = [];

export function paintOverview(accounts = lastAccounts) {
  lastAccounts = accounts;
  els.allAccountsGrid.querySelector(".all-account-no-data")?.remove();
  state.overviewNames = [];
  updateGrid(accounts);
  renderOverviewPrivacy();
}

export function patchOverview({ id, patch }) {
  updateGrid.patch(id, patch);
}

export async function renderAllAccountsQuota() {
  const requestId = ++state.allAccountsRequestId;
  try {
    const data = await readAccountSnapshot(api.getAllAccountsQuota);
    if (requestId !== state.allAccountsRequestId || !Array.isArray(data?.accounts)) return;
    paintOverview(data.accounts);
  } catch (error) {
    if (requestId !== state.allAccountsRequestId) return;
    paintOverview([]);
    const empty = node("p", "all-account-no-data");
    empty.textContent = t("全部账号额度暂时不可用");
    els.allAccountsGrid.append(empty);
    if (error instanceof Error) console.warn(error.message);
  }
}

export function wireOverview() {
  els.overviewPrivacyBtn.addEventListener("click", toggleOverviewPrivacy);
  els.overviewRefreshBtn.addEventListener("click", refreshAllAccountsQuota);
  renderOverviewPrivacy();
}
