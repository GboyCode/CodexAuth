import { createAccountQuotaMetric } from "../shared/meters.mjs";
import { q, t } from "../shared/ui.mjs";
import { formatDate } from "./feedback.mjs";

export function createAccountQuotaDetails(account) {
  const details = document.createElement("section");
  details.className = "account-quota-details";
  details.id = `quota-details-${account.id}`;
  const credentialStatus = document.createElement("p");
  credentialStatus.className = "account-detail-status";
  credentialStatus.textContent = account.needsReauth ? t(account.reauthReason || "需要重新登录")
    : account.accessTokenExpired ? t("登录凭证待刷新，使用时会尝试自动续期。")
      : account.lastSyncedAt ? t("最近同步 {0}", formatDate(account.lastSyncedAt)) : t("最近切换 {0}", formatDate(account.lastSwitchedAt));
  details.append(credentialStatus);
  const health = document.createElement("p");
  health.className = "account-detail-status";
  const checked = account.onlineQuotaStatus?.checkedAt ?? account.quotaSnapshot?.checkedAt;
  health.textContent = [
    !account.needsReauth && !account.accessTokenExpired && t("登录正常"),
    checked && t("最近查询 {0}", formatDate(checked)),
    account.nextQuotaCheck && t("预计刷新 {0}", formatDate(account.nextQuotaCheck)),
  ].filter(Boolean).join(" · ");
  if (health.textContent) details.append(health);

  if (!account.needsReauth) {
    const check = document.createElement("button");
    check.className = "account-action";
    check.dataset.accountAction = "refresh";
    check.textContent = t("刷新额度");
    details.append(check);
  }
  if (account.onlineQuotaStatus?.error) {
    const warning = document.createElement("p");
    warning.className = "account-quota-empty";
    warning.textContent = account.quotaSnapshot ? t("更新失败 · 显示缓存") : t("更新失败");
    warning.title = q.quotaFailureDetail(account.onlineQuotaStatus);
    details.append(warning);
  }

  const snapshot = account.quotaSnapshot;
  const resets = document.createElement("p");
  resets.className = "account-reset-credits";
  resets.textContent = q.resetCreditsLabel(snapshot?.resetCredits, { compact: true });
  resets.title = q.resetCreditsLabel(snapshot?.resetCredits);
  if (!snapshot) {
    const empty = document.createElement("p");
    empty.className = "account-quota-empty";
    empty.textContent = t("暂无数据");
    details.append(empty, resets);
    return details;
  }

  const summary = document.createElement("div");
  summary.className = "account-quota-summary";

  const source = document.createElement("span");
  source.textContent = q.formatSnapshotTime(snapshot.checkedAt);

  const plan = document.createElement("strong");
  plan.textContent = q.formatPlanType(snapshot.planType || account.planType);
  summary.append(source, plan);

  const grid = document.createElement("div");
  grid.className = "account-quota-grid";
  grid.append(createAccountQuotaMetric("session", snapshot.session), createAccountQuotaMetric("weekly", snapshot.weekly));

  details.append(summary, resets, grid);
  for (const bucket of snapshot.additional ?? []) {
    const label = document.createElement("p");
    label.className = "account-quota-foot";
    label.textContent = bucket.label || bucket.limitId;
    const windows = document.createElement("div");
    windows.className = "account-quota-grid";
    windows.append(createAccountQuotaMetric("session", bucket.session), createAccountQuotaMetric("weekly", bucket.weekly));
    details.append(label, windows);
  }
  return details;
}
