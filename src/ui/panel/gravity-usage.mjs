import { api, createAccountList, node, setText, t } from "../shared/ui.mjs";
import { createMeter, renderQuotaWindows } from "../shared/meters.mjs";
import { state } from "./context.mjs";
import { flashRefreshState, formatDate, showToast, withAction } from "./feedback.mjs";
import { toggleOverviewPrivacy } from "./overview.mjs";

export function groupBuckets(usage, group) {
  const matched = (usage?.buckets || []).filter(bucket => group === "gemini"
    ? /^gemini/i.test(bucket.id) || /gemini/i.test(bucket.group)
    : /^3p/i.test(bucket.id) || /claude|gpt/i.test(bucket.group));
  const find = kind => matched.find(b => b.window === kind || b.id?.endsWith("-" + kind));
  return { fiveHour: find("5h"), weekly: find("weekly"), matched };
}

// Antigravity reports reset times in milliseconds. Shared meters expect seconds.
function quotaWindows(usage, group) {
  const { fiveHour, weekly } = groupBuckets(usage, group);
  function convert(bucket, windowMinutes) {
    if (!bucket || !Number.isFinite(bucket.remainingPercent)) return { windowMinutes };
    return { windowMinutes, usedPercent: 100 - bucket.remainingPercent,
      resetsAt: bucket.resetsAt ? bucket.resetsAt / 1000 : null };
  }
  return { session: convert(fiveHour, 300), weekly: convert(weekly, 10080) };
}

export function renderGroupDetails(details, usage) {
  details.replaceChildren();
  if (!usage?.buckets?.length) {
    setText(details, t("暂无额度数据，切换至此账号后可刷新"));
    return;
  }
  for (const [group, label] of [["gemini", "Gemini"], ["3p", "Claude / GPT"]]) {
    const title = node("div", "account-quota-summary");
    setText(title, label);
    const grid = node("div", "account-quota-grid");
    const quota = quotaWindows(usage, group);
    for (const kind of ["session", "weekly"]) {
      const meter = createMeter(kind);
      meter.update(quota[kind]);
      grid.append(meter.element);
    }
    details.append(title, grid);
  }
}

function freshness(usage) {
  return usage?.checkedAt ? t("最近查询 {0}", formatDate(usage.checkedAt)) : t("暂无数据");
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
  view.statsRefreshBtn.disabled = true;
  view.overviewRefreshStatus.hidden = false;
  const selector = node("div", "page-tabs");
  selector.setAttribute("role", "group");
  view.statsRefreshBtn.before(selector);
  original.after(page);

  let snapshot;
  let group = "gemini";
  let temporary;
  let refreshing = false;
  for (const [id, label] of [["gemini", "Gemini"], ["3p", "Claude / GPT"]]) {
    const button = node("button", "page-tab");
    button.type = "button";
    button.dataset.group = id;
    button.textContent = label;
    button.onclick = () => { group = id; paint(snapshot); };
    selector.append(button);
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
      setText(plan, account.tier || "--");
      plan.title = plan.textContent;
      setText(note, [account.isActive && t("当前账号"), freshness(account.usage)].filter(Boolean).join(" · "));
      const quota = quotaWindows(account.usage, group);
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
    if (!current?.signedIn || active || temporary?.subject !== current.subject) temporary = null;
    const usage = active?.usage || temporary?.usage;
    const canQuery = cli?.installed && cli.supportsUsage && current?.signedIn;
    view.statsRefreshBtn.disabled = refreshing || !canQuery || usageBusy ||
      ["starting", "waiting", "verifying"].includes(login?.state);
    view.statsRefreshBtn.title = t("刷新当前账号额度");
    view.overviewRefreshBtn.title = t("刷新已保存的额度记录");
    selector.setAttribute("aria-label", t("模型组"));
    for (const button of selector.children) {
      const selected = button.dataset.group === group;
      button.classList.toggle("active", selected);
      button.setAttribute("aria-pressed", String(selected));
    }
    renderQuotaWindows(view, quotaWindows(usage, group));
    setText(view.planType, active?.tier || current?.tier || "--");
    view.planType.title = view.planType.textContent;
    setText(view.quotaSource, next ? freshness(usage) : t("读取中"));
    setText(view.creditsInfo, !next ? "" : !current?.signedIn ? t("请在账号页登录 Antigravity")
      : !canQuery ? t("请在账号页检查 agy CLI") : group === "gemini" ? "Gemini" : "Claude / GPT");
    setText(view.overviewRefreshStatus, t("其他账号显示上次查询结果"));
    const privacy = state.overviewEmailsHidden ? t("显示邮箱") : t("隐藏邮箱");
    view.overviewPrivacyBtn.title = privacy;
    view.overviewPrivacyBtn.setAttribute("aria-label", privacy);
    view.overviewPrivacyBtn.setAttribute("aria-pressed", String(state.overviewEmailsHidden));
    updateGrid(accounts);
    empty.hidden = !next || accounts.length > 0;
    setText(empty, t("暂无已保存账号"));
  }

  view.overviewPrivacyBtn.onclick = () => { toggleOverviewPrivacy(); paint(snapshot); };
  view.overviewRefreshBtn.onclick = async () => {
    let ok = false;
    await withAction(view.overviewRefreshBtn, t("刷新中"), async () => { ok = Boolean(await refresh()); });
    flashRefreshState(view.overviewRefreshBtn, ok ? "done" : "error");
  };

  async function refreshUsage(button) {
    if (refreshing) return;
    refreshing = true;
    const subject = snapshot?.current?.subject;
    let ok = false;
    await withAction(button, t("刷新中"), async () => {
      const result = await api.gravityAuthUsage();
      if (subject && !snapshot?.activeAccountId) temporary = { subject, usage: result.usage };
      ok = Boolean(await refresh());
      if (ok) showToast(t("Antigravity 额度已刷新"));
    });
    refreshing = false;
    paint(snapshot);
    if (button === view.statsRefreshBtn) flashRefreshState(button, ok ? "done" : "error");
  }
  view.statsRefreshBtn.onclick = () => refreshUsage(view.statsRefreshBtn);
  paint(null);
  return { paint, refreshUsage, repaint: () => paint(snapshot) };
}
