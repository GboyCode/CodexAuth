const platform = require("./config");
const dashboardService = require("./dashboard");
const notifications = require("./notifications");
const quotaRefresh = require("./quota-refresh");
const subscriptions = require("./subscriptions");

async function checkAccountQuota(accountId) {
  if (typeof accountId !== "string") throw new Error("请选择账号。");
  const scope = await dashboardService.dashboardScope();
  if (scope.hasCurrentAuth && scope.accountId === accountId) {
    if (platform.isMac) {
      const onlineResult = await quotaRefresh.refreshMacActiveAccountOnline(accountId);
      if (onlineResult?.refreshed) {
        return { refreshed: true, available: null, reason: "在线额度已更新。" };
      }
      const result = await dashboardService.getQuota({ force: true });
      const refreshed = !!result.quota && !["unavailable", "account-cache"].includes(result.quota.source);
      notifications.broadcastStateChanged({ scope: "quota" });
      return { refreshed, available: null, reason: refreshed ? "额度已刷新" : result.quota?.error };
    }
    const quota = await dashboardService.desktopQuotaReader.refresh(scope);
    subscriptions.getSubscriptions().check(accountId).catch(() => {});
    return { refreshed: !!quota, available: null, reason: quota ? "在线额度已更新。"
      : dashboardService.desktopQuotaReader.getStatus(scope)?.error ?? "当前账号在线查询未成功，请确认 Codex 已打开且有可用任务。" };
  }
  const result = await quotaRefresh.getOnlineAccounts().check(accountId, { force: true, manual: true });
  subscriptions.getSubscriptions().check(accountId).catch(() => {});
  notifications.broadcastStateChanged({ scope: "quota" });
  return { refreshed: !!result.quota, available: result.available, reason: result.reason ?? (result.available === true ? "在线额度可用。"
    : result.available === false ? "当前额度不足，自动切换会跳过此账号。" : "额度数据不完整，暂不能确认可用。") };
}

module.exports = {
  checkAccountQuota,
};
