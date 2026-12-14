import { renderQuotaWindows } from "../shared/meters.mjs";
import { createPoll, createRefreshQueue } from "../shared/refresh.mjs";
import { api, q, t } from "../shared/ui.mjs";
import { els, state } from "./context.mjs";
import { flashRefreshState, formatDate, showToast, withAction } from "./feedback.mjs";
import { isRefreshing, renderAllAccountsQuota } from "./overview.mjs";

function usageScopeLabel(scope, quota) {
  if (quota?.source === "account-cache") return t("当前账号缓存");
  if (scope?.since) return t("当前账号自 {0} 后", formatDate(scope.since));
  return t("全部本地日志");
}

export function renderQuotaPanel(dashboard) {
  state.quotaDashboard = dashboard;
  const quota = dashboard?.quota;
  renderQuotaWindows(els, quota);
  els.planType.textContent = q.formatPlanType(quota?.planType);
  const sourceText = q.quotaFreshnessLabel(quota);
  els.quotaSource.textContent = quota?.error ? t("{0} · 更新失败", sourceText) : sourceText;
  els.quotaSource.title = [usageScopeLabel(dashboard?.scope, quota), q.quotaEstimateStatusLabel(quota).replace(/^ · /, ""), quota?.error].filter(Boolean).join("\n");
  els.creditsInfo.textContent =
    quota?.credits?.balance !== undefined && quota?.credits?.balance !== null
      ? t("余额 {0}", quota.credits.balance)
      : t("余额 --");
  els.resetCreditsInfo.textContent = q.resetCreditsLabel(quota?.resetCredits, { compact: true });
  els.resetCreditsInfo.title = q.resetCreditsLabel(quota?.resetCredits);
}

const readDashboard = createRefreshQueue(async force => {
  try {
    const dashboard = await api.getQuota({ force, online: force && api.platform === "win32" });
    renderQuotaPanel(dashboard);
    if (force) showToast(dashboard?.refreshError || dashboard?.quota?.error || t("额度已刷新"));
    return !dashboard?.refreshError && !dashboard?.quota?.error;
  } finally {
    if (!isRefreshing()) await renderAllAccountsQuota();
  }
});

export async function loadDashboard(silent = false, queue = true) {
  if (silent) return readDashboard({ queue });
  let ok = false;
  await withAction(els.statsRefreshBtn, t("刷新中"), async () => {
    ok = await readDashboard({ force: true });
  });
  flashRefreshState(els.statsRefreshBtn, ok ? "done" : "error");
}

const poll = createPoll(8000,
  () => loadDashboard(true, false).catch(error => showToast(error.message)));

export function syncDashboardPoll() {
  // macOS already receives the main process minute tick via state:changed.
  poll(api.platform !== "darwin" && !document.hidden && state.activePage === "usage");
}

function setActivePage(page) {
  const isUsage = page === "usage";
  state.activePage = page;
  for (const key of ["accounts", "usage", "gravity"]) {
    const tab = document.getElementById(key + "Tab");
    tab.classList.toggle("active", page === key);
    tab.setAttribute("aria-selected", String(page === key));
    document.getElementById(key + "Page").classList.toggle("active", page === key);
  }

  syncDashboardPoll();
  if (isUsage) {
    loadDashboard(true).catch((error) => showToast(error.message));
    if (state.snapshot?.settings?.autoRefreshQuota === true) {
      api.refreshStaleQuotas?.().catch(() => {});
    }
  }
}

export function wireDashboard(refreshGravity) {
  document.getElementById("gravityTab").addEventListener("click", () => {
    setActivePage("gravity");
    refreshGravity();
  });
  els.accountsTab.addEventListener("click", () => setActivePage("accounts"));
  els.usageTab.addEventListener("click", () => setActivePage("usage"));
  els.statsRefreshBtn.addEventListener("click", () => loadDashboard(false).catch((error) => showToast(error.message)));
}
