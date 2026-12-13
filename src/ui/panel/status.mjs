import { api, identityLabel, t } from "../shared/ui.mjs";
import { els, state } from "./context.mjs";
import { formatDate, showToast } from "./feedback.mjs";

export function renderStatus(snapshot) {
  const current = snapshot.current;
  els.platformLabel.textContent = t("{0} 本地", snapshot.platformName || t("本机"));
  els.credentialProtection.textContent = snapshot.credentialProtection || t("操作系统当前用户安全存储");
  if (current?.exists && !current.error) {
    els.currentIdentity.textContent = identityLabel(current);
  } else if (current?.exists && current.error) {
    els.currentIdentity.textContent = t("登录信息无法读取");
  } else {
    els.currentIdentity.textContent = t("未检测到 Codex 登录");
  }
  els.currentPath.textContent = current?.error ? `${snapshot.authPath} · ${current.error}` : snapshot.authPath;
  els.accountCount.textContent = String(snapshot.accounts.length);
  els.storePath.textContent = snapshot.storeRoot;
  els.storePath.title = t("打开账号存储目录");
  const d = snapshot.diagnostics;
  if (d) {
    const report = d.report;
    els.diagnosticsInfo.textContent = [
      `Coding Auth ${d.version} · Codex ${d.codexVersion ?? t("版本未知")}`,
      t("文件凭据：{0} · 账号同步：{1}", d.fileCredentials ? t("正常") : t("需检查"), d.authSynchronized ? t("一致") : t("待同步")),
      report?.lastKeepAliveCheck && t("上次保活检查 {0}", formatDate(report.lastKeepAliveCheck)),
      report?.lastQuotaAttempt && t("上次额度查询尝试 {0}", formatDate(report.lastQuotaAttempt)),
      report?.scheduleRetry && t("调度读取失败，{0} 重试", formatDate(report.scheduleRetry)),
      report?.rateLimitUntil > Date.now() && t("限流暂停至 {0}", formatDate(report.rateLimitUntil)),
    ].filter(Boolean).join("\n");
    els.recoveryInfo.hidden = !d.recovery;
    if (d.recovery) els.recoveryInfo.textContent = t("已从加密快照恢复 {0} 个账号，{1} 个未恢复。原文件保留于 {2}", d.recovery.recovered, d.recovery.skipped, d.recovery.path);
  }
}

export function wireStatus() {
  document.querySelector("#copyDiagnostics").addEventListener("click", async () => {
    const report = state.snapshot?.diagnostics?.report;
    if (!report) return showToast(t("暂无数据"));
    const field = document.querySelector("#diagnosticText");
    field.value = JSON.stringify(report, null, 2);
    try {
      await navigator.clipboard.writeText(field.value);
      field.hidden = true;
      showToast(t("已复制脱敏报告"));
    } catch {
      field.hidden = false;
      field.focus();
      field.select();
    }
  });
  els.storePath.addEventListener("click", () => {
    if (state.snapshot?.storeRoot) api.openPath(state.snapshot.storeRoot).catch(error => showToast(error.message));
  });
}
