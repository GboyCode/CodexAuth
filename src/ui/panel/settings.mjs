import { renderResume, wireResume } from "../shared/resume.mjs";
import { api, t } from "../shared/ui.mjs";
import { els, state } from "./context.mjs";
import { showToast } from "./feedback.mjs";

const supportsRecovery = platform => ["darwin", "win32"].includes(platform);

function renderCountdownSetting(snapshot) {
  const saved = snapshot?.settings?.autoSwitchCountdownSeconds ?? 5;
  const input = els.autoSwitchCountdownSeconds;
  if (!input) return;
  input.value = state.countdownDraft ?? saved;
  const seconds = input.valueAsNumber;
  const dirty = state.countdownDraft !== null && seconds !== saved;
  const disabled = state.savingCountdown || !supportsRecovery(snapshot?.platform) || snapshot?.settings?.autoSwitchOnLimit !== true;
  input.disabled = disabled;
  els.countdownDecrease.disabled = disabled || seconds <= 0;
  els.countdownIncrease.disabled = disabled || seconds >= 300;
  els.countdownConfirm.disabled = disabled || !dirty;
  els.countdownConfirm.textContent = state.savingCountdown ? t("保存中") : state.countdownSaved && !dirty ? t("已保存") : t("确定");
  els.countdownHelp.hidden = !dirty;
  els.countdownHelp.textContent = dirty ? t("未保存 · 当前 {0} 秒", saved) : "";
}

export function renderSettings(snapshot) {
  if (api.platform === "darwin") {
    const label = document.querySelector("#restartAfterSwitchLabel");
    label.dataset.i18n = "切换后重启";
    label.textContent = t("切换后重启");
  }
  const trayLabel = document.getElementById("trayQuotaLabel");
  trayLabel.dataset.i18n = api.platform === "win32" ? "托盘额度" : "菜单栏额度";
  trayLabel.textContent = api.platform === "win32" ? t("托盘额度") : t("菜单栏额度");
  const mode = snapshot?.settings?.trayQuotaMode || "follow";
  els.trayQuotaInputs.forEach(input => {
    input.checked = input.value === mode;
    input.closest(".scope-tab").classList.toggle("active", input.checked);
  });
  window.CodexLoginItemUI?.render(snapshot);
  const language = window.CodexI18n.normalizeLanguage(snapshot?.settings?.language);
  els.languageInputs.forEach((input) => {
    input.checked = input.value === language;
    input.closest(".language-option").classList.toggle("active", input.checked);
  });
  els.quotaModeHint.textContent = t("后台额度刷新和定时保活可分别关闭；Antigravity 支持在不切换登录的情况下刷新全部已保存账号额度。手动查询、自动切换、Windows 订阅检查与更新检查独立运行。");
  if (els.restartAfterSwitch) {
    els.restartAfterSwitch.checked = snapshot?.settings?.restartAfterSwitch !== false;
  }
  els.tokenKeepAlive.checked = snapshot?.settings?.tokenKeepAlive !== false;
  if (els.autoRefreshQuota) {
    els.autoRefreshQuota.checked = snapshot?.settings?.autoRefreshQuota !== false;
  }
  if (els.autoSwitchOnLimit) {
    els.autoSwitchOnLimit.checked = snapshot?.settings?.autoSwitchOnLimit === true;
    els.autoSwitchOnLimit.disabled = !supportsRecovery(snapshot?.platform);
  }
  renderResume(snapshot);
  const instant = snapshot?.platform === "win32" && snapshot?.settings?.switchOnExhaustion === true;
  els.switchOnExhaustion.checked = instant;
  els.switchOnExhaustion.disabled = snapshot?.platform !== "win32" || snapshot?.settings?.autoSwitchOnLimit !== true;
  if (els.autoResetOnWeeklyLimit) {
    const help = document.getElementById("autoResetHelp");
    help.dataset.i18n = instant ? "额度耗尽即换号时暂停用卡" : "无可用账号时，消耗一张卡";
    help.textContent = t(help.dataset.i18n);
    els.autoResetOnWeeklyLimit.checked = !instant && snapshot?.settings?.autoResetOnWeeklyLimit === true;
    els.autoResetOnWeeklyLimit.disabled = instant || snapshot?.platform !== "win32" || snapshot?.settings?.autoSwitchOnLimit !== true;
  }
  renderCountdownSetting(snapshot);
  const supported = supportsRecovery(snapshot?.platform);
  const enabled = snapshot?.settings?.autoSwitchOnLimit === true;
  const recovery = snapshot?.autoRecovery;
  const labels = { checking: t("检查中"), countdown: t("即将切换"), waiting: t("等待中"), switching: t("切换中"), resuming: t("恢复中"), attention: t("需处理") };
  els.autoRecoverySummary.textContent = supported && recovery?.manual && labels[recovery.state]
    ? t("本次续做：{0}", labels[recovery.state])
    : supported && !enabled ? t("自动切换：关闭")
    : t("自动切换：{0}", !supported ? t("不支持") : labels[recovery?.state] || t("开启"));
  const showNotice = supported && (enabled || recovery?.manual) && recovery?.message && !["disabled", "watching"].includes(recovery.state);
  els.recoveryNotice.hidden = !showNotice;
  els.recoveryNotice.textContent = showNotice ? t(recovery.message) : "";
  els.autoRecoveryStatus.hidden = supported && !showNotice;
  els.autoRecoveryStatus.textContent = !supported ? t("自动切换与续任务仅支持 Windows 桌面版。") : showNotice ? t(recovery.message) : "";
  renderSwitchHint(snapshot);
  document.dispatchEvent(new Event("settingschange"));
}

function renderSwitchHint(snapshot) {
  els.switchEffect.textContent = document.getElementById("resumeTasks").checked
    ? snapshot?.platform === "win32"
      ? t("仅续最近首条任务，限 30 分钟内中断，额度不足时继续换号")
      : t("续做近 30 分钟的额度或登录中断，额度不足时继续换号")
    : snapshot?.settings?.restartAfterSwitch !== false
      ? t("切换账号将重启 Codex") : t("切换后需手动重启 Codex 才能生效");
}

export function wireSettings(render) {
  wireResume(render, showToast);
  function bindOptions(inputs, key) {
    inputs.forEach((input) => input.addEventListener("change", async () => {
      if (!input.checked) return;
      const hadFocus = document.activeElement === input;
      inputs.forEach((option) => { option.disabled = true; });
      try {
        render(await api.updateSettings({ [key]: input.value }));
      } catch (error) {
        showToast(error.message);
        renderSettings(state.snapshot);
      } finally {
        inputs.forEach((option) => { option.disabled = false; });
        if (hadFocus && document.activeElement === document.body) input.focus({ preventScroll: true });
      }
    }));
  }
  bindOptions(els.languageInputs, "language");
  bindOptions(els.trayQuotaInputs, "trayQuotaMode");
  function syncRestartHint() {
    if (!els.restartBtn) return;
    const isGravity = ["gravity", "gravityUsage"].includes(state.activePage) && api.gravityRestart;
    els.restartBtn.title = isGravity ? t("重启 Antigravity") : t("重启 Codex");
  }
  els.settingsBtn.addEventListener("click", () => { syncRestartHint(); els.settingsDialog.showModal(); });
  els.autoRecoverySummary.addEventListener("click", () => { syncRestartHint(); els.settingsDialog.showModal(); });

  function bindToggle(key, message) {
    const input = els[key];
    input.addEventListener("change", async () => {
      const enabled = input.checked;
      input.disabled = true;
      try {
        const snapshot = await api.updateSettings({ [key]: enabled });
        input.disabled = false;
        render(snapshot);
        if (message) showToast(message(enabled));
      } catch (error) {
        input.disabled = false;
        renderSettings(state.snapshot);
        showToast(error.message);
      }
    });
  }
  bindToggle("restartAfterSwitch");
  bindToggle("switchOnExhaustion");
  bindToggle("tokenKeepAlive");
  bindToggle("autoRefreshQuota", enabled => enabled ? t("已开启后台自动刷新额度") : t("已关闭后台自动刷新额度"));
  bindToggle("autoSwitchOnLimit", enabled => enabled ? t("已开启自动切换与续任务") : t("已关闭自动切换"));
  bindToggle("autoResetOnWeeklyLimit", enabled => enabled ? t("已开启自动使用重置卡") : t("已关闭自动使用重置卡"));

  const editCountdown = () => {
    if (state.savingCountdown || els.autoSwitchCountdownSeconds.disabled) return;
    state.countdownDraft = els.autoSwitchCountdownSeconds.value;
    state.countdownSaved = false;
    renderCountdownSetting(state.snapshot);
  };
  els.autoSwitchCountdownSeconds?.addEventListener("input", editCountdown);
  for (const [button, step] of [[els.countdownDecrease, -1], [els.countdownIncrease, 1]]) {
    button?.addEventListener("click", () => {
      const input = els.autoSwitchCountdownSeconds;
      const value = Number.isFinite(input.valueAsNumber) ? input.valueAsNumber : state.snapshot?.settings?.autoSwitchCountdownSeconds ?? 5;
      input.value = Math.max(0, Math.min(300, Math.round(value) + step));
      editCountdown();
    });
  }
  const saveCountdown = async () => {
    const input = els.autoSwitchCountdownSeconds;
    if (state.savingCountdown || input.disabled) return;
    const seconds = input.valueAsNumber;
    if (!input.checkValidity() || !Number.isInteger(seconds)) {
      showToast(t("请输入 0–300 的整数秒数。"));
      input.focus();
      return;
    }
    if (seconds === (state.snapshot?.settings?.autoSwitchCountdownSeconds ?? 5)) return;
    state.savingCountdown = true;
    renderCountdownSetting(state.snapshot);
    try {
      render(await api.updateSettings({ autoSwitchCountdownSeconds: seconds }));
      state.countdownDraft = null;
      state.countdownSaved = true;
    }
    catch (error) { showToast(error.message); }
    finally {
      state.savingCountdown = false;
      renderSettings(state.snapshot);
    }
  };
  els.countdownConfirm?.addEventListener("click", saveCountdown);
  els.autoSwitchCountdownSeconds?.addEventListener("keydown", (event) => {
    if (event.key === "Enter") { event.preventDefault(); saveCountdown(); }
  });
  els.settingsDialog.addEventListener("close", () => {
    state.countdownDraft = null;
    state.countdownSaved = false;
    renderCountdownSetting(state.snapshot);
  });
}
