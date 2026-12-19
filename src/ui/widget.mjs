import { renderQuotaWindows } from "./shared/meters.mjs";
import { createPoll, createRefreshQueue, readAccountSnapshot, rememberAccountPatch } from "./shared/refresh.mjs";
import { api, identityLabel, q, t } from "./shared/ui.mjs";
import { patchWidgetAccount, renderAccounts, wireRows } from "./widget/accounts.mjs";
import { els, isMacPanel, showToast, widgetState } from "./widget/context.mjs";
import { resetRestartConfirm, syncRestartButton, wireControls } from "./widget/controls.mjs";
import { clearGravityQuick, refreshGravityQuick } from "./widget/gravity.mjs";
import { queueAccountListOverflowUpdate, wirePanelFocus } from "./widget/layout.mjs";
import { destroyAccountPopover, wirePopover } from "./widget/popover.mjs";
import { deferWhileDragging, wireReorder } from "./widget/reorder.mjs";

document.body.classList.toggle("mac-tray-panel", isMacPanel);
const REFRESH_MS = 5000;
let revision = 0;

function renderQuotaFreshness(quota) {
  els.quotaFreshness.textContent = q.quotaFreshnessLabel(quota, { compact: true, inline: true });
  els.quotaFreshness.title = q.quotaFreshnessLabel(quota, { compact: true });
}

function syncPinLabels() {
  const label = document.body.classList.contains("pinned") ? t("取消钉住：恢复拖动") : t("钉住：置顶并锁定位置");
  els.pinBtn.title = label;
  els.pinBtn.setAttribute("aria-label", label);
}

function render(snapshot, dashboard) {
  if (window.CodexI18n.setLanguage(snapshot?.settings?.language)) {
    syncPinLabels();
    syncRestartButton();
  }
  els.currentIdentity.textContent = snapshot.current?.exists ? identityLabel(snapshot.current) : t("未检测到登录");
  const quota = dashboard?.quota;
  renderQuotaWindows(els, quota, true);
  renderQuotaFreshness(quota);
  els.resetCreditsInfo.textContent = q.resetCreditsLabel(quota?.resetCredits, { compact: true, inline: true });
  els.resetCreditsInfo.title = q.resetCreditsLabel(quota?.resetCredits);
  renderAccounts(snapshot);
}

const readWidget = createRefreshQueue(async force => {
  if (widgetState.gravity || deferWhileDragging(force)) return;
  const ticket = revision;
  try {
    const snapshot = await readAccountSnapshot(async () => {
      const [state, dashboard] = await Promise.all([
        api.getState(true), api.getQuota(force ? { force: true, online: true } : undefined),
      ]);
      return { ...state, dashboard };
    });
    if (ticket !== revision || deferWhileDragging(force)) return;
    render(snapshot, snapshot.dashboard);
    if (force) showToast(snapshot.dashboard?.refreshError || snapshot.dashboard?.quota?.error ||
      t("额度已刷新"));
  } catch (error) {
    if (ticket === revision) {
      if (els.currentIdentity.textContent === t("读取中")) els.currentIdentity.textContent = t("暂无数据");
      showToast(error instanceof Error ? error.message : String(error));
    }
  }
});

function refresh(silent = true, queue = true) {
  if (widgetState.gravity || deferWhileDragging(!silent)) return;
  return readWidget({ force: !silent, queue });
}

let syncProvider;
const providers = document.getElementById("widgetProviders");
if (api.gravityAuthState) {
  const codex = document.getElementById("codexQuick");
  const gravity = document.getElementById("gravityQuick");
  providers.hidden = false;
  document.body.classList.add("dual-widget");
  function select(next, publish) {
    if (next === widgetState.gravity) return;
    revision++;
    destroyAccountPopover();
    widgetState.gravity = next;
    providers.dataset.provider = next ? "gravity" : "codex";
    if (publish) api.selectProvider?.(next ? "gravity" : "codex").catch(error => showToast(error.message));
    clearGravityQuick();
    resetRestartConfirm();
    els.toast.classList.remove("show");
    codex.setAttribute("aria-pressed", String(!next));
    gravity.setAttribute("aria-pressed", String(next));
    els.accountList.hidden = next;
    document.getElementById("resumeOption").hidden = next;
    document.getElementById("resumeTasks").checked = false;
    els.gravityList.hidden = !next;
    els.currentIdentity.textContent = t("读取中");
    renderQuotaWindows(els, null, true);
    for (const label of [els.quotaFreshness, els.resetCreditsInfo]) {
      label.textContent = "--";
      label.title = "";
    }
    queueAccountListOverflowUpdate();
    syncVisibility();
  }
  syncProvider = provider => select(provider === "gravity", false);
  codex.onclick = () => select(false, true);
  gravity.onclick = () => select(true, true);
}
window.addEventListener("storage", event => {
  if (event.key === "codexauth.language" && window.CodexI18n.setLanguage(event.newValue)) {
    syncPinLabels();
    syncRestartButton();
    syncVisibility();
  }
});
document.addEventListener("update-status", event => showToast(event.detail));
wirePanelFocus();
wireControls(refreshGravityQuick);
wirePopover(refresh);
wireReorder(refresh);
wireRows(refresh);
els.refreshBtn.addEventListener("click", () => widgetState.gravity ? refreshGravityQuick(true) : refresh(false));
api.onStateChanged(payload => {
  if (payload?.scope === "provider") return syncProvider?.(payload.provider);
  if (document.hidden) return;
  if (widgetState.gravity) {
    if (payload?.scope === "gravity") refreshGravityQuick();
    return;
  }
  if (payload?.scope === "recovery" && payload.state === "attention" && payload.message) {
    showToast(payload.message);
    return;
  }
  if (payload?.scope === "account-quota") {
    rememberAccountPatch(payload);
    if (!deferWhileDragging(false)) patchWidgetAccount(payload);
    return;
  }
  if (payload?.scope === "accounts" || payload?.scope === "quota") return refresh();
});

const poll = createPoll(REFRESH_MS, () => refresh(true, false));
function syncVisibility() {
  poll(!isMacPanel && !document.hidden && !widgetState.gravity);
  if (!document.hidden) {
    if (widgetState.gravity) refreshGravityQuick(false, false, true);
    else refresh();
  }
}
document.addEventListener("visibilitychange", syncVisibility);
if (isMacPanel) api.onMacPanelVisibility?.(({ visible }) => { if (visible) syncVisibility(); });
syncVisibility();
