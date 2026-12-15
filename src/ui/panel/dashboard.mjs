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

export function wireDashboard(refreshGravity) {
  const codex = document.getElementById("codexTab");
  const gravity = document.getElementById("gravityTab");
  let useGravity = false;
  let usage = false;

  function select(nextGravity, nextUsage, requestStale = false) {
    useGravity = nextGravity;
    usage = nextUsage;
    state.activePage = useGravity ? (usage ? "gravityUsage" : "gravity") : (usage ? "usage" : "accounts");
    codex.setAttribute("aria-pressed", String(!useGravity));
    gravity.setAttribute("aria-pressed", String(useGravity));
    for (const [tab, active] of [[els.accountsTab, !usage], [els.usageTab, usage]]) {
      tab.classList.toggle("active", active);
      tab.setAttribute("aria-selected", String(active));
    }
    for (const page of document.querySelectorAll(".shell > .page")) {
      page.classList.toggle("active", page.id === state.activePage + "Page");
    }
    syncDashboardPoll();
    if (useGravity) {
      refreshGravity();
    } else if (usage) {
      loadDashboard(true).catch(error => showToast(error.message));
      if (requestStale && state.snapshot?.settings?.autoRefreshQuota === true) {
        api.refreshStaleQuotas?.().catch(() => {});
      }
    }
  }

  function chooseProvider(next) {
    if (next === useGravity) return;
    select(next, usage);
    api.selectProvider?.(next ? "gravity" : "codex").catch(error => showToast(error.message));
  }
  codex.onclick = () => chooseProvider(false);
  gravity.onclick = () => chooseProvider(true);
  els.accountsTab.onclick = () => select(useGravity, false);
  els.usageTab.onclick = () => select(useGravity, true, true);
  els.statsRefreshBtn.addEventListener("click", () => loadDashboard(false).catch(error => showToast(error.message)));
  // Native restore and the other window's selection must not echo a write.
  return provider => {
    if (useGravity !== (provider === "gravity")) select(provider === "gravity", usage);
  };
}
