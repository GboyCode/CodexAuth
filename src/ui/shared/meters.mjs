import { node, q, setText, t } from "./ui.mjs";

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
