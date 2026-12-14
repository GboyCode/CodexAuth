import { renderQuotaWindows } from "./shared/meters.mjs";
import { createPoll, createRefreshQueue, readAccountSnapshot, rememberAccountPatch } from "./shared/refresh.mjs";
import { api, identityLabel, q, t } from "./shared/ui.mjs";
import { patchWidgetAccount, renderAccounts, wireRows } from "./widget/accounts.mjs";
import { els, isMacPanel, showToast } from "./widget/context.mjs";
import { restartArmed, wireControls } from "./widget/controls.mjs";
import { wireGravityQuick } from "./widget/gravity.mjs";
import { wirePanelFocus } from "./widget/layout.mjs";
import { wirePopover } from "./widget/popover.mjs";
import { deferWhileDragging, wireReorder } from "./widget/reorder.mjs";

document.body.classList.toggle("mac-tray-panel", isMacPanel);
const REFRESH_MS = 5000;

function renderQuotaFreshness(quota) {
  els.quotaFreshness.textContent = q.quotaFreshnessLabel(quota, { compact: true, inline: true });
  els.quotaFreshness.title = q.quotaFreshnessLabel(quota, { compact: true });
}

function render(snapshot, dashboard) {
  if (window.CodexI18n.setLanguage(snapshot?.settings?.language)) {
    const label = document.body.classList.contains("pinned") ? t("取消钉住：恢复拖动") : t("钉住：置顶并锁定位置");
    els.pinBtn.title = label;
    els.pinBtn.setAttribute("aria-label", label);
    if (restartArmed) els.restartBtn.textContent = t("确认重启");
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
  if (deferWhileDragging(force)) return;
  try {
    const snapshot = await readAccountSnapshot(async () => {
      const [state, dashboard] = await Promise.all([
        api.getState(true), api.getQuota(force ? { force: true, online: !isMacPanel } : undefined),
      ]);
      return { ...state, dashboard };
    });
    if (deferWhileDragging(force)) return;
    render(snapshot, snapshot.dashboard);
    if (force) showToast(snapshot.dashboard?.refreshError || snapshot.dashboard?.quota?.error ||
      (isMacPanel ? t("已刷新本地数据") : t("额度已刷新")));
  } catch (error) {
    showToast(error instanceof Error ? error.message : String(error));
  }
});

function refresh(silent = true, queue = true) {
  if (deferWhileDragging(!silent)) return;
  return readWidget({ force: !silent, queue });
}

wireGravityQuick();
wirePanelFocus();
wireControls();
wirePopover(refresh);
wireReorder(refresh);
wireRows(refresh);
els.refreshBtn.addEventListener("click", () => refresh(false));
api.onStateChanged(payload => {
  if (document.hidden) return;
  if (payload?.scope === "account-quota") {
    rememberAccountPatch(payload);
    if (!deferWhileDragging(false)) patchWidgetAccount(payload);
    return;
  }
  if (payload?.scope === "accounts" || payload?.scope === "quota") return refresh();
});

const poll = createPoll(REFRESH_MS, () => refresh(true, false));
function syncVisibility() {
  poll(!isMacPanel && !document.hidden);
  if (!document.hidden) refresh();
}
document.addEventListener("visibilitychange", syncVisibility);
syncVisibility();
