import { readAccountSnapshot } from "../shared/refresh.mjs";
export function createBatchRefresh({ api, els, t, flashRefreshState, paintOverview, updateFailure, renderAllAccountsQuota, q }) {
  const failures = new Map();
  let refreshing = false;

  async function refreshAllAccountsQuota() {
    if (refreshing) return;
    refreshing = true;
    failures.clear();
    flashRefreshState(els.overviewRefreshBtn, null);
    els.overviewRefreshBtn.disabled = true;
    els.overviewRefreshBtn.setAttribute("aria-busy", "true");
    els.overviewRefreshBtn.textContent = t("读取账号…");
    els.overviewRefreshStatus.hidden = false;
    els.overviewRefreshStatus.textContent = t("正在读取账号列表…");
    let refreshOutcome = null;
    try {
      const data = await readAccountSnapshot(api.getAllAccountsQuota);
      if (!Array.isArray(data?.accounts)) throw new Error(t("账号列表暂时不可用，请稍后重试。"));
      paintOverview(data.accounts);
      const total = data.accounts.length;
      let completed = 0, refreshed = 0;
      for (const account of data.accounts) {
        els.overviewRefreshBtn.textContent = t("刷新中 {0}/{1}", completed, total);
        els.overviewRefreshStatus.textContent = t("正在刷新额度…");
        try {
          const result = await api.checkAccountQuota(account.id);
          if (result?.refreshed) refreshed++;
          else failures.set(account.id, { at: Date.now(), reason: result?.reason || t("在线查询未成功。") });
        } catch {
          failures.set(account.id, { at: Date.now(), reason: t("在线查询失败，请稍后重试。") });
        }
        completed++;
        els.overviewRefreshBtn.textContent = t("刷新中 {0}/{1}", completed, total);
        if (failures.has(account.id)) updateFailure(account.id);
      }
      if (total) await renderAllAccountsQuota();
      els.overviewRefreshStatus.textContent = total
        ? t("已刷新 {0}/{1} 个账号{2}", refreshed, total, refreshed < total ? t(" · {0} 个失败", total - refreshed) : "")
        : t("暂无账号");
      if (total > 0) {
        refreshOutcome = refreshed === total ? "done" : refreshed > 0 ? "partial" : "error";
      }
    } catch (error) {
      els.overviewRefreshStatus.textContent = error.message || t("批量刷新失败，请稍后重试。");
      refreshOutcome = "error";
    } finally {
      refreshing = false;
      els.overviewRefreshBtn.disabled = false;
      els.overviewRefreshBtn.removeAttribute("aria-busy");
      els.overviewRefreshBtn.textContent = t("刷新全部");
      if (refreshOutcome) flashRefreshState(els.overviewRefreshBtn, refreshOutcome);
    }
  }

  function overviewQuotaFailure(account) {
    const snapshotAt = Date.parse(account.quotaSnapshot?.checkedAt);
    const failed = failures.get(account.id);
    if (failed && (!Number.isFinite(snapshotAt) || snapshotAt <= failed.at)) return failed.reason;
    const status = account.onlineQuotaStatus;
    return status?.error && (!Number.isFinite(snapshotAt) || Date.parse(status.checkedAt) >= snapshotAt)
      ? q.quotaFailureDetail(status) : null;
  }

  return { refreshAllAccountsQuota, overviewQuotaFailure, isRefreshing: () => refreshing };
}
