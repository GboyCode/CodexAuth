import { api, createAccountList, node, setText, t } from "../shared/ui.mjs";
import { createMeter, gravityPlan, gravityUsageStatus, geminiQuota, renderQuotaWindows, unsavedLoginKey } from "../shared/meters.mjs";
import { state } from "./context.mjs";
import { flashRefreshState, formatDate, showToast, withAction } from "./feedback.mjs";
import { toggleOverviewPrivacy } from "./overview.mjs";

export function renderGeminiDetails(details, quota) {
  const grid = node("div", "account-quota-grid");
  for (const kind of ["session", "weekly"]) {
    const meter = createMeter(kind);
    meter.update(quota[kind]);
    grid.append(meter.element);
  }
  details.replaceChildren(grid);
}

function freshness(usage) {
  return usage?.checkedAt ? t("最近查询 {0}", formatDate(usage.checkedAt)) : t("暂无数据");
}

function paintPlan(element, tier, state, cli) {
  const plan = gravityPlan(tier);
  let title = plan ? tier : "";
  let text = plan || "--";
  if (!plan && state === "pending") {
    text = title = t("查询中…");
  } else if (!plan && state === "upgrade") {
    text = t("需升级");
    title = t("当前 agy 版本为 {0}，请升级到 1.5.22 或更高版本后刷新套餐。", cli?.version || t("版本未知"));
  } else if (!plan && state === "unavailable") {
    text = t("未获取");
    title = t("暂未获取到套餐，可点「刷新」重试。");
  }
  setText(element, text);
  element.title = title;
}

// Clone the empty shell before the first Codex read. Each platform owns its
// own nodes so late refreshes cannot paint the other platform's dashboard.
export function createGravityUsage(refresh) {
  const original = document.getElementById("usagePage");
  const page = original.cloneNode(true);
  const view = {};
  page.id = "gravityUsagePage";
  for (const part of page.querySelectorAll("[id]")) {
    const id = part.id;
    view[id] = part;
    part.id = "gravity" + id[0].toUpperCase() + id.slice(1);
  }
  view.allAccountsGrid.setAttribute("aria-labelledby", view.overviewTitle.id);
  view.resetCreditsInfo.remove();
  view.overviewRefreshBtn.disabled = true;
  view.overviewRefreshStatus.hidden = true;
  const cliBanner = node("section", "gravity-cli-banner gravity-usage-cli-banner");
  cliBanner.id = "gravityUsageCliBanner";
  cliBanner.hidden = true;
  const cliCopy = node("div", "gravity-cli-copy");
  const cliTitle = node("strong");
  cliTitle.id = "gravityUsageCliTitle";
  const cliDesc = node("p", "small-copy");
  cliDesc.id = "gravityUsageCliDesc";
  cliCopy.append(cliTitle, cliDesc);
  const cliActions = node("div", "gravity-cli-actions");
  const cliInstallBtn = node("button", "primary-btn");
  cliInstallBtn.id = "gravityUsageCliInstallBtn";
  cliInstallBtn.type = "button";
  const cliRefreshBtn = node("button", "ghost-btn");
  cliRefreshBtn.id = "gravityUsageCliRefreshBtn";
  cliRefreshBtn.type = "button";
  cliActions.append(cliInstallBtn, cliRefreshBtn);
  cliBanner.append(cliCopy, cliActions);
  page.querySelector(".quota-grid").before(cliBanner);
  cliInstallBtn.onclick = () => api.openAppLink("antigravity-cli").catch(e => showToast(e.message));
  cliRefreshBtn.onclick = () => withAction(cliRefreshBtn, t("检测中"), () => refresh(true, true));
  original.after(page);

  let snapshot;
  let temporary;
  let refreshing = false;
  let batchRefreshing = false;
  const failures = new Map();

  function failureFor(account) {
    const failed = failures.get(account.id);
    if (!failed) return null;
    const checkedAt = Number(account.usage?.checkedAt);
    return (!Number.isFinite(checkedAt) || checkedAt <= failed.at) ? failed.reason : null;
  }

  function card() {
    const element = node("article", "all-account-card");
    const header = node("div", "all-account-head");
    const name = node("strong");
    const plan = node("span", "plan-badge");
    const note = node("p", "all-account-status");
    const session = createMeter("session", { overview: true });
    const weekly = createMeter("weekly", { overview: true });
    header.append(name, plan);
    element.append(header, note, session.element, weekly.element);
    return { element, update(account, index) {
      element.classList.toggle("active", Boolean(account.isActive));
      setText(name, state.overviewEmailsHidden ? t("账号 {0}", index + 1) : account.displayName || account.email || "Antigravity");
      paintPlan(plan, account.tier, account.planState, snapshot?.cli);
      const failure = failureFor(account);
      setText(note, [
        account.isActive && t("当前账号"),
        gravityUsageStatus(account) || (failure && t("更新失败")),
        freshness(account.usage),
      ].filter(Boolean).join(" · "));
      note.title = failure ? t(failure) : note.textContent;
      const quota = geminiQuota(account.usage);
      session.update(quota.session);
      weekly.update(quota.weekly);
    }};
  }
  const updateGrid = createAccountList(view.allAccountsGrid, card);
  const empty = node("p", "all-account-no-data");
  view.allAccountsGrid.after(empty);

  function paint(next) {
    snapshot = next;
    const { accounts = [], current, cli, login, usageBusy } = next || {};
    const active = accounts.find(a => a.isActive);
    if (temporary && temporary.key !== unsavedLoginKey(snapshot)) temporary = null;
    const usage = active?.usage || temporary?.usage;
    const cliReady = Boolean(cli?.installed && cli.supportsUsage);
    const showCliBanner = Boolean(cli && !cliReady);
    cliBanner.hidden = !showCliBanner;
    if (showCliBanner) {
      if (!cli.installed) {
        setText(cliTitle, t("未检测到官方 Antigravity CLI (agy)"));
        setText(cliDesc, t("粘贴授权码绑定多账号与读取剩余额度均依赖官方 agy CLI。安装完成后点击右侧刷新即可启用。"));
        setText(cliInstallBtn, t("前往官方下载安装 ↗"));
      } else {
        setText(cliTitle, t("Antigravity CLI 版本过旧"));
        setText(cliDesc, t("当前 CLI 版本（{0}）暂不支持额度查询，建议升级到 1.1.11 及以上后刷新状态。", cli.version || t("版本未知")));
        setText(cliInstallBtn, t("查看官方安装文档 ↗"));
      }
      if (!cliRefreshBtn.hasAttribute("aria-busy")) setText(cliRefreshBtn, t("刷新安装状态"));
    }
    const canQuery = cliReady && Boolean(current?.signedIn);
    const busyLogin = ["starting", "waiting", "verifying"].includes(login?.state);
    if (!batchRefreshing) {
      view.overviewRefreshBtn.disabled = refreshing || !cliReady || (!accounts.length && !canQuery) || Boolean(usageBusy) || busyLogin;
      view.overviewRefreshBtn.title = t("刷新全部账号额度");
    }
    renderQuotaWindows(view, geminiQuota(usage));
    const tier = active?.tier?.trim() || current?.tier?.trim();
    paintPlan(view.planType, tier, active?.planState, cli);
    setText(view.quotaSource, next ? gravityUsageStatus(active) || freshness(usage) : t("读取中"));
    setText(view.creditsInfo, !next ? "" : !current?.signedIn ? t("请在账号页登录 Antigravity")
      : !canQuery ? t("请在账号页检查 agy CLI") : "Gemini");
    const privacy = state.overviewEmailsHidden ? t("显示邮箱") : t("隐藏邮箱");
    view.overviewPrivacyBtn.title = privacy;
    view.overviewPrivacyBtn.setAttribute("aria-label", privacy);
    view.overviewPrivacyBtn.setAttribute("aria-pressed", String(state.overviewEmailsHidden));
    updateGrid(accounts);
    empty.hidden = !next || accounts.length > 0;
    setText(empty, t("暂无已保存账号"));
  }

  view.overviewPrivacyBtn.onclick = () => { toggleOverviewPrivacy(); paint(snapshot); };

  async function refreshUnsaved() {
    const key = unsavedLoginKey(snapshot);
    if (key) {
      const result = await api.gravityAuthUsage();
      const next = await refresh();
      if (!result.accountId && result.usage && key === unsavedLoginKey(next)) {
        temporary = { key, usage: result.usage };
        paint(next);
        return true;
      }
    }
    throw new Error(t("在线查询失败，请稍后重试。"));
  }

  async function refreshAllAccounts() {
    if (batchRefreshing || refreshing) return;
    batchRefreshing = true;
    failures.clear();
    flashRefreshState(view.overviewRefreshBtn, null);
    view.overviewRefreshBtn.disabled = true;
    view.overviewRefreshBtn.setAttribute("aria-busy", "true");
    view.overviewRefreshBtn.textContent = t("读取账号…");
    view.overviewRefreshStatus.hidden = false;
    view.overviewRefreshStatus.textContent = t("正在读取账号列表…");
    paint(snapshot);
    let refreshOutcome = null;
    try {
      const latest = await refresh(snapshot?.cli?.supportsSilentUsage === false);
      if (!Array.isArray(latest?.accounts)) throw new Error(t("账号列表暂时不可用，请稍后重试。"));
      const list = latest.accounts;
      const unsaved = latest.current?.signedIn && !latest.activeAccountId && !list.some(a => a.isActive);
      const targets = unsaved ? [null, ...list] : list;
      const total = targets.length;
      let completed = 0;
      let refreshed = 0;
      for (const account of targets) {
        view.overviewRefreshBtn.textContent = t("刷新中 {0}/{1}", completed, total);
        view.overviewRefreshStatus.textContent = t("正在刷新额度…");
        try {
          if (account) {
            await api.gravityAuthUsage(account.id);
            failures.delete(account.id);
          } else {
            await refreshUnsaved();
          }
          refreshed++;
        } catch (error) {
          if (account) failures.set(account.id, {
            at: Date.now(),
            reason: (error instanceof Error ? error.message : String(error)) || t("在线查询失败，请稍后重试。"),
          });
        }
        completed++;
        view.overviewRefreshBtn.textContent = t("刷新中 {0}/{1}", completed, total);
        if (account) await refresh();
      }
      view.overviewRefreshStatus.textContent = total
        ? t("已刷新 {0}/{1} 个账号{2}", refreshed, total, refreshed < total ? t(" · {0} 个失败", total - refreshed) : "")
        : t("暂无账号");
      if (total > 0) {
        refreshOutcome = refreshed === total ? "done" : refreshed > 0 ? "partial" : "error";
      }
    } catch (error) {
      view.overviewRefreshStatus.textContent = (error instanceof Error ? error.message : String(error)) || t("批量刷新失败，请稍后重试。");
      refreshOutcome = "error";
    } finally {
      batchRefreshing = false;
      view.overviewRefreshBtn.removeAttribute("aria-busy");
      view.overviewRefreshBtn.textContent = t("刷新全部");
      paint(snapshot);
      if (refreshOutcome) flashRefreshState(view.overviewRefreshBtn, refreshOutcome);
    }
  }
  view.overviewRefreshBtn.onclick = () => refreshAllAccounts();

  async function refreshAccountUsage(account, button) {
    if (refreshing || batchRefreshing) return;
    refreshing = true;
    paint(snapshot);
    const targetId = account?.id || null;
    const unsaved = !targetId && !snapshot?.activeAccountId;
    await withAction(button, t("刷新中"), async () => {
      try {
        if (!unsaved) {
          if (targetId) await api.gravityAuthUsage(targetId);
          else await api.gravityAuthUsage();
          failures.delete(targetId || snapshot.activeAccountId);
        }
        if (unsaved ? await refreshUnsaved() : await refresh()) {
          const label = account?.displayName || account?.email;
          showToast(account && !account.isActive && label
            ? t("已刷新 {0} 额度", label)
            : t("Antigravity 额度已刷新"));
        }
      } catch (error) {
        if (targetId) {
          failures.set(targetId, {
            at: Date.now(),
            reason: (error instanceof Error ? error.message : String(error)) || t("在线查询失败，请稍后重试。"),
          });
        }
        throw error;
      }
    });
    refreshing = false;
    paint(snapshot);
  }

  async function refreshUsage(button) {
    return refreshAccountUsage(null, button);
  }
  paint(null);
  return {
    paint,
    refreshUsage,
    refreshAccountUsage,
    isBusy: () => refreshing || batchRefreshing,
    repaint: () => paint(snapshot),
  };
}
