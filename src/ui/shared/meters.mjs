import { node, q, setText, t } from "./ui.mjs";

export function gravityPlan(tier) {
  const label = typeof tier === "string" ? tier.trim() : "";
  if (/^(?:Gemini )?Enterprise$/i.test(label)) return "ENTERPRISE";
  const short = label.match(/^(?:Google AI )?(Free|Pro|Ultra|Plus)$/i);
  return short ? short[1].toUpperCase() : label;
}

// Temporary quota is scoped to an unsaved login. Legacy sessions may
// expose only an email. Never share a snapshot between anonymous logins.
export function unsavedLoginKey(auth) {
  const current = auth?.current;
  if (!current?.signedIn || current.matchedAccountId || auth.activeAccountId || auth.accounts?.some(a => a.isActive)) return null;
  if (current.subject) return "sub:" + current.subject;
  const email = current.email?.trim().toLowerCase();
  return email?.includes("@") ? "email:" + email : null;
}

export function gravityUsageStatus(account) {
  if (!account?.usageError) return "";
  const cached = Boolean(account.usage?.checkedAt);
  if (account.usageError === "reauth") return cached ? t("需重新登录 · 缓存") : t("需重新登录");
  return cached ? t("刷新失败 · 缓存") : t("刷新失败");
}

// Only Gemini windows belong in the Antigravity panel. The CLI timestamps
// are milliseconds, while the Codex meters expect Unix seconds.
export function geminiQuota(usage) {
  const buckets = Array.isArray(usage?.buckets) ? usage.buckets : [];
  function read(kind, windowMinutes) {
    const bucket = buckets.find(b => b.id === "gemini-" + kind)
      ?? buckets.find(b => /^gemini\b/i.test(b.group) && b.window === kind && !/^3p-/.test(b.id));
    if (!Number.isFinite(bucket?.remainingPercent)) return { windowMinutes };
    return { windowMinutes, usedPercent: 100 - bucket.remainingPercent,
      resetsAt: bucket.resetsAt ? bucket.resetsAt / 1000 : null };
  }
  return { session: read("5h", 300), weekly: read("weekly", 10080) };
}

function updateWindow(parts, kind, quotaWindow, compact, round = false) {
  const { title, value, meter, fill, foot } = parts;
  if (title) setText(title, q.quotaWindowLabel(kind, quotaWindow));
  setText(value, q.formatRemainingText(quotaWindow));
  meter.classList.toggle("estimated", q.isEstimatedWindow(quotaWindow));
  const remaining = q.displayRemainingPercent(quotaWindow) ?? 0;
  const width = (round ? Math.round(remaining) : remaining) + "%";
  if (fill.style.width !== width) fill.style.width = width;
  setText(foot, quotaWindow ? q.formatUsedFootnote(quotaWindow, { compact }) : t("暂无数据"));
}

export function renderQuotaWindows(els, quota, compact = false) {
  for (const kind of ["session", "weekly"]) {
    const value = els[kind + "Percent"];
    const fill = els[kind + "Meter"];
    updateWindow({
      title: els[kind + "WindowTitle"], value, meter: fill.parentElement, fill, foot: els[kind + "Reset"],
    }, kind, quota?.[kind], compact);
    const card = value.closest(".quota-card");
    // The widget places both windows in one card.
    const estimated = compact ? [quota?.session, quota?.weekly].some(q.isEstimatedWindow)
      : q.isEstimatedWindow(quota?.[kind]);
    card?.classList.toggle("estimated", estimated);
  }
}

export function createQuotaPreview() {
  const element = node("div", "account-quota-preview");
  const metrics = ["session", "weekly"].map(kind => {
    const metric = node("div");
    const label = node("span");
    const value = node("strong");
    metric.append(label, value);
    element.append(metric);
    return quota => {
      const data = quota?.[kind];
      setText(label, q.windowTitle(kind, data));
      setText(value, q.formatRemainingText(data));
      metric.title = q.formatUsedFootnote(data);
    };
  });
  return { element, update: quota => metrics.forEach(update => update(quota)) };
}

export function createMeter(kind, { compact = false, overview = false } = {}) {
  const element = node("div", overview ? "all-account-meter-row" : "account-quota-metric");
  const head = node("div", overview ? "all-account-meter-head" : compact ? "account-quota-line" : "account-quota-head");
  const title = node("span");
  const value = node("strong");
  head.append(title, value);
  const meter = node("div", overview ? "all-account-meter" : "account-quota-meter");
  const fill = node("span");
  meter.append(fill);
  const foot = node("p", overview ? "all-account-meter-foot" : compact ? "" : "account-quota-foot");
  element.append(head, meter, foot);
  return { element, update: data => updateWindow({ title, value, meter, fill, foot }, kind, data, compact, overview) };
}

export function createAccountQuotaMetric(kind, data, compact = false) {
  const metric = createMeter(kind, { compact });
  metric.update(data);
  return metric.element;
}
