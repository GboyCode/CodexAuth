import { createPoll, createRefreshQueue } from "../shared/refresh.mjs";
import { api } from "../shared/ui.mjs";
import { els, state } from "./context.mjs";
import { showToast } from "./feedback.mjs";
import { isRefreshing, renderAllAccountsQuota } from "./overview.mjs";

const readDashboard = createRefreshQueue(() => {
  if (!isRefreshing()) return renderAllAccountsQuota();
});

export function loadDashboard(queue = true) {
  return readDashboard({ queue });
}

const poll = createPoll(8000,
  () => loadDashboard(false).catch(error => showToast(error.message)));

export function syncDashboardPoll() {
  // macOS already receives the main process minute tick via state:changed.
  poll(api.platform !== "darwin" && !document.hidden && state.activePage === "usage");
}

export function wireDashboard(refreshGravity) {
  const providerTabs = document.querySelector(".provider-tabs");
  const pageTabs = document.querySelector(".page-tabs");
  const codex = document.getElementById("codexTab");
  const gravity = document.getElementById("gravityTab");
  let useGravity = false;
  let usage = false;

  function select(nextGravity, nextUsage, requestStale = false) {
    const providerChanged = nextGravity !== useGravity;
    const usageChanged = nextUsage !== usage;
    const enter = providerChanged ? "provider" : usageChanged ? "tab" : "";
    useGravity = nextGravity;
    usage = nextUsage;
    state.activePage = useGravity ? (usage ? "gravityUsage" : "gravity") : (usage ? "usage" : "accounts");
    if (providerTabs) providerTabs.dataset.provider = useGravity ? "gravity" : "codex";
    if (pageTabs) pageTabs.dataset.tab = usage ? "usage" : "accounts";
    codex.setAttribute("aria-pressed", String(!useGravity));
    gravity.setAttribute("aria-pressed", String(useGravity));
    for (const [tab, active] of [[els.accountsTab, !usage], [els.usageTab, usage]]) {
      tab.classList.toggle("active", active);
      tab.setAttribute("aria-selected", String(active));
    }
    for (const page of document.querySelectorAll(".shell > .page")) {
      const active = page.id === state.activePage + "Page";
      if (active && enter) page.dataset.enter = enter;
      else if (!active) delete page.dataset.enter;
      page.classList.toggle("active", active);
    }
    syncDashboardPoll();
    if (useGravity) {
      refreshGravity();
    } else if (usage) {
      loadDashboard().catch(error => showToast(error.message));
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
  // Native restore and the other window's selection must not echo a write.
  return provider => {
    if (useGravity !== (provider === "gravity")) select(provider === "gravity", usage);
  };
}
