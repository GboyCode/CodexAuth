import { api, createAccountList, node, q, setText, t } from "../shared/ui.mjs";
import { gravityPlan, gravityUsageStatus, geminiQuota, renderQuotaWindows, unsavedLoginKey } from "../shared/meters.mjs";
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
  const header = node("div", "gravity-row-head");
  const plan = node("span", "gravity-row-plan");
  header.append(name, plan);
  label.append(header, sub);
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
        const result = await api.gravityAuthSwitch(id);
        const restart = result?.desktop?.installed && result?.restartAfterSwitch !== false;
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
    setText(plan, gravityPlan(account.tier));
    plan.hidden = !plan.textContent;
    plan.title = account.tier || "";
    setText(sub, gravityUsageStatus(account) || parts.join(" · ") || t("暂无数据"));
    element.setAttribute("aria-current", String(active));
    btn.className = active ? "" : "primary";
    btn.disabled = active || Boolean(switching) || usageRefreshing;
    setText(btn, active ? t("当前") : id === "primary" ? t("打开") : switching === id ? t("切换中") : t("切换"));
  }};
}

const cliBanner = document.getElementById("gravityWidgetCliBanner");
const cliText = document.getElementById("gravityWidgetCliText");
const cliInstallBtn = document.getElementById("gravityWidgetCliInstallBtn");
const cliRefreshBtn = document.getElementById("gravityWidgetCliRefreshBtn");
if (cliInstallBtn) {
  cliInstallBtn.onclick = () => api.openAppLink?.("antigravity-cli").catch(err => showToast(err.message));
}
if (cliRefreshBtn) {
  cliRefreshBtn.onclick = () => refreshGravityQuick(true, true);
}

const rows = createAccountList(els.gravityList, accountRow);
function paintCliBanner(cli) {
  if (!cliBanner) return;
  const show = Boolean(widgetState.gravity && cli && (!cli.installed || !cli.supportsUsage));
  cliBanner.hidden = !show;
  if (!show) return;
  setText(cliText, !cli.installed ? t("未检测到 agy CLI") : t("agy CLI 版本过旧"));
  setText(cliInstallBtn, !cli.installed ? t("安装 CLI ↗") : t("更新 CLI ↗"));
  setText(cliRefreshBtn, usageRefreshing ? t("检测中") : t("刷新检测"));
  cliRefreshBtn.disabled = Boolean(switching) || usageRefreshing;
}

function render(auth) {
  if (!widgetState.gravity) return;
  snapshot = auth;
  const { accounts = [], current, desktop, cli } = auth || {};
  paintCliBanner(cli);
  const active = accounts.find(a => a.isActive);
  if (temporary && temporary.key !== unsavedLoginKey(snapshot)) temporary = null;
  const usage = current?.signedIn ? active?.usage || temporary?.usage : null;
  els.currentIdentity.textContent = !auth ? t("读取中") : !current?.signedIn ? t("未检测到登录")
    : active?.email || current.email || active?.displayName || t("已登录（未保存）");
  renderQuotaWindows(els, geminiQuota(usage), true);
  els.quotaFreshness.textContent = gravityUsageStatus(active) || (usage?.checkedAt ? q.formatSnapshotTime(usage.checkedAt) : t("暂无数据"));
  els.quotaFreshness.title = els.quotaFreshness.textContent;
  const tier = active?.tier?.trim() || current?.tier?.trim();
  const plan = gravityPlan(tier);
  els.resetCreditsInfo.textContent = plan ? "Gemini · " + plan : "Gemini";
  els.resetCreditsInfo.title = tier || "Gemini";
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
  if (cliBanner) cliBanner.hidden = true;
  els.gravityList.querySelector(".empty")?.remove();
  rows([]);
  els.refreshBtn.disabled = false;
}

export async function refreshGravityQuick(manual = false, announceCli = false, checkLogin = false) {
  if (!widgetState.gravity || document.hidden || switching) return;
  // Native completion broadcasts arrive before the manual reply. That
  // reply rereads state and may be the only source of an unsaved quota.
  if (usageRefreshing && (manual || !checkLogin)) return;
  const ticket = ++revision;
  const current = () => widgetState.gravity && ticket === revision;
  let startedManual = false;
  try {
    if (manual) {
      startedManual = true;
      usageRefreshing = true;
      render(snapshot);
    }
    let auth = await api.gravityAuthState(manual, checkLogin);
    if (!current()) return;
    if (manual && auth.current?.signedIn && auth.cli?.supportsUsage && !auth.usageBusy) {
      const key = unsavedLoginKey(auth);
      const result = await api.gravityAuthUsage();
      if (!current()) return;
      auth = await api.gravityAuthState(false);
      if (!current()) return;
      if (key && key === unsavedLoginKey(auth) && !result.accountId && result.usage) {
        temporary = { key, usage: result.usage };
      } else if (!result.accountId && !auth.activeAccountId) {
        throw new Error(t("在线查询失败，请稍后重试。"));
      }
      showToast(announceCli && auth.cli?.version
        ? t("已检测到 Antigravity CLI v{0}", auth.cli.version)
        : t("Antigravity 额度已刷新"));
    } else if (announceCli) {
      if (auth.cli?.installed) {
        showToast(auth.cli.version
          ? t("已检测到 Antigravity CLI v{0}", auth.cli.version)
          : t("已检测到 Antigravity CLI"));
      } else {
        showToast(t("仍未检测到 agy CLI，请确认已完成安装"));
      }
    } else if (manual) {
      showToast(auth.cli && !auth.cli.installed
        ? t("请先安装官方 Antigravity CLI (agy)")
        : t("已刷新本地数据"));
    }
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
