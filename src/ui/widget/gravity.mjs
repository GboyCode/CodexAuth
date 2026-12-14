import { api, createAccountList, node, q, setText, t } from "../shared/ui.mjs";
import { geminiQuota, renderQuotaWindows } from "../shared/meters.mjs";
import { els, showToast, widgetState } from "./context.mjs";
import { resetRestartConfirm, syncRestartButton } from "./controls.mjs";
import { queueAccountListOverflowUpdate } from "./layout.mjs";

let revision = 0;
let snapshot = null;
let temporary;
let switching = null;
let usageRefreshing = false;

function accountRow(id) {
  const element = node("div", "account-row");
  const label = node("div", "account-label");
  const name = node("strong");
  const sub = node("small");
  const btn = node("button");
  label.append(name, sub);
  element.append(label, btn);
  if (id === "primary") element.dataset.gravityId = id;
  else element.dataset.gravityAuthId = id;
  btn.onclick = async () => {
    if (switching || !widgetState.gravity) return;
    switching = id;
    resetRestartConfirm();
    render(snapshot);
    try {
      if (id === "primary") await api.gravityOpen("primary");
      else {
        const restart = (snapshot?.restartAfterSwitch ?? widgetState.restartAfterSwitch) !== false;
        await api.gravityAuthSwitch(id, restart);
        if (widgetState.gravity) {
          showToast(restart ? t("已切换 Antigravity 账号并重启客户端") : t("已切换 Antigravity 账号"));
        }
      }
    } catch (err) {
      if (widgetState.gravity) showToast(err.message);
    } finally {
      switching = null;
      await refreshGravityQuick();
    }
  };
  return { element, update(account) {
    const active = Boolean(account.isActive);
    const { session, weekly } = geminiQuota(account.usage);
    const parts = [];
    if (session.usedPercent != null) parts.push(t("5h {0}%", Math.round(100 - session.usedPercent)));
    if (weekly.usedPercent != null) parts.push(t("周 {0}%", Math.round(100 - weekly.usedPercent)));
    setText(name, account.displayName || account.email || "Antigravity");
    setText(sub, parts.join(" · ") || account.tier || t("暂无数据"));
    element.setAttribute("aria-current", String(active));
    btn.className = active ? "" : "primary";
    btn.disabled = active || Boolean(switching) || usageRefreshing;
    setText(btn, active ? t("当前") : id === "primary" ? t("打开") : switching === id ? t("切换中") : t("切换"));
  }};
}

const rows = createAccountList(els.gravityList, accountRow);
function render(auth) {
  if (!widgetState.gravity) return;
  snapshot = auth;
  const { accounts = [], current, desktop } = auth || {};
  const active = accounts.find(a => a.isActive);
  if (!current?.signedIn || active || temporary?.subject !== current.subject) temporary = null;
  const usage = current?.signedIn ? active?.usage || temporary?.usage : null;
  els.currentIdentity.textContent = !auth ? t("读取中") : !current?.signedIn ? t("未检测到登录")
    : active?.email || current.email || active?.displayName || t("已登录（未保存）");
  renderQuotaWindows(els, geminiQuota(usage), true);
  els.quotaFreshness.textContent = usage?.checkedAt ? q.formatSnapshotTime(usage.checkedAt) : t("暂无数据");
  els.quotaFreshness.title = els.quotaFreshness.textContent;
  els.resetCreditsInfo.textContent = "Gemini";
  els.resetCreditsInfo.title = active?.tier || current?.tier || "Gemini";
  els.refreshBtn.disabled = Boolean(switching) || usageRefreshing;
  if (widgetState.gravityDesktop?.running !== desktop?.running) resetRestartConfirm();
  widgetState.gravityDesktop = desktop;
  syncRestartButton();
  els.restartBtn.disabled ||= Boolean(switching);
  els.gravityList.querySelector(".empty")?.remove();
  const visible = !accounts.length && desktop?.installed
    ? [{ id: "primary", displayName: t("默认窗口"), usage }] : accounts;
  rows(visible);
  if (!visible.length && auth && desktop) {
    const empty = node("p", "empty");
    empty.textContent = t("未找到 Antigravity 桌面版。");
    els.gravityList.append(empty);
  }
  queueAccountListOverflowUpdate();
}

export function clearGravityQuick() {
  revision++;
  snapshot = null;
  widgetState.gravityDesktop = null;
  els.gravityList.querySelector(".empty")?.remove();
  rows([]);
  els.refreshBtn.disabled = false;
}

export async function refreshGravityQuick(manual = false) {
  if (!widgetState.gravity || document.hidden || switching) return;
  if (manual && usageRefreshing) return;
  const ticket = ++revision;
  const current = () => widgetState.gravity && ticket === revision;
  let startedManual = false;
  try {
    if (manual) {
      startedManual = true;
      usageRefreshing = true;
      render(snapshot);
    }
    let auth = await api.gravityAuthState(false);
    if (!current()) return;
    if (manual && auth.current?.signedIn && auth.cli?.supportsUsage && !auth.usageBusy) {
      const subject = auth.current.subject;
      const result = await api.gravityAuthUsage();
      if (!current()) return;
      auth = await api.gravityAuthState(false);
      if (!current()) return;
      if (subject && subject === auth.current?.subject) temporary = { subject, usage: result.usage };
      showToast(t("Antigravity 额度已刷新"));
    } else if (manual) showToast(t("已刷新本地数据"));
    snapshot = auth;
  } catch (err) {
    if (current()) {
      showToast(err.message);
      if (!snapshot) snapshot = {};
    }
  } finally {
    if (startedManual) usageRefreshing = false;
    if (current()) render(snapshot);
    else if (startedManual && widgetState.gravity) refreshGravityQuick();
  }
}
