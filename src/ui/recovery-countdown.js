const t = (...args) => window.CodexI18n.t(...args);
const api = window.codexAuth;
const seconds = document.querySelector("#seconds");
const card = document.querySelector("main");
const cancel = document.querySelector("#cancelBtn");
const title = document.querySelector("#title");
const badge = document.querySelector("#countdownBadge");
let lastState = null;
function render(state) {
  if (!state) return;
  lastState = state;
  seconds.textContent = state.seconds;
  const recent = state.provider === "codex" && state.recent && state.taskCount === 1;
  const showTarget = state.provider === "codex" && (state.quotaFirst || state.fallback || recent);
  document.querySelector("#fallbackInfo").hidden = !showTarget;
  if (state.quotaFirst) {
    document.querySelector("#fallbackTarget").textContent = t("将核验备用账号");
    document.querySelector("#fallbackCount").textContent = t("任务可能中断");
  } else if (showTarget) {
    document.querySelector("#fallbackTarget").textContent = t("下一账号 {0}", state.targetLabel);
    const left = state.remainingPercent;
    document.querySelector("#fallbackCount").textContent = Number.isInteger(left) && left >= 0 && left <= 100
      ? t("待续任务 {0} · 剩余 {1}%", state.taskCount, left)
      : t("待续任务 {0}", state.taskCount);
  }
  const cancelHint = state.manual ? "取消本次续做和后续换号" : "仅取消本次，自动恢复保持开启";
  cancel.dataset.i18nTitle = cancelHint;
  cancel.title = t(cancelHint);
  if (state.provider === "antigravity") {
    title.textContent = t("Antigravity 额度用尽");
    if (badge) badge.textContent = state.restart === false ? t("切换 Antigravity") : t("重启 Antigravity");
    document.querySelector("#countdownAction").textContent = t("秒后切换账号");
    card.title = state.restart === false
      ? t("切换到 {0}（不重启客户端）", state.targetLabel)
      : t("切换到 {0} 并重启 Antigravity（不自动续任务）", state.targetLabel);
    return;
  }
  const left = state.remainingPercent;
  const verified = !showTarget && !state.usesReset && Number.isInteger(left) && left >= 0 && left <= 100;
  if (badge) badge.textContent = verified ? t("最低剩余 {0}%", left) : t("重启 Codex");
  if (state.quotaFirst) {
    title.textContent = state.fallback ? t("额度不足，继续换号") : t("额度已用尽，准备换号");
    document.querySelector("#countdownAction").textContent = t("秒后检查并换号");
    card.title = t("核实有可用账号后重启 Codex，不等待其他任务结束。运行中的任务可能中断。");
    return;
  }
  title.textContent = state.usesReset
    ? t("将使用 1 张重置卡")
    : state.authRevoked
      ? t("登录已失效，自动切换账号")
      : state.fallback ? t("额度不足，继续换号")
        : recent ? t("换号后继续中断任务") : verified ? t("换号并重启 Codex") : t("自动切换账号");
  document.querySelector("#countdownAction").textContent = state.taskCount === 0 ? t("秒后切换账号") : t("秒后继续任务");
  card.title = state.taskCount === 0 ? t("切换到 {0} 并打开原对话", state.targetLabel) : t("切换到 {0}，重启 Codex 并继续 {1} 个任务", state.targetLabel, state.taskCount);
}
async function cancelOnce() {
  if (cancel.disabled) return;
  cancel.disabled = true;
  try { await api.cancelRecoveryCountdown(); }
  catch { cancel.disabled = false; cancel.textContent = t("重试取消"); }
}
cancel.addEventListener("click", cancelOnce);
document.addEventListener("keydown", (event) => { if (event.key === "Escape") cancelOnce(); });
api.onRecoveryCountdown(render);
function syncLanguage() {
  return api.getState(true).then(snapshot => {
    window.CodexI18n.setLanguage(snapshot?.settings?.language);
    render(lastState);
  }).catch(() => {});
}
syncLanguage();
api.onStateChanged(payload => {
  if (payload?.scope === "accounts") return syncLanguage();
});
api.readyRecoveryCountdown().then(render).catch(cancelOnce);
