const { normalizeCountdownSeconds } = require("../recovery-countdown");
const platform = require("./config");
const quotaRefresh = require("./quota-refresh");
const preferences = require("./preferences");
const recoveryService = require("./recovery");
const runtime = require("./runtime");
const appState = require("./app-state");
const indexStore = require("./account-store");

async function updateSettings(patch) {
  const nextPatch = { ...patch };
  if (Object.prototype.hasOwnProperty.call(nextPatch, "autoSwitchCountdownSeconds")
    && nextPatch.autoSwitchCountdownSeconds !== normalizeCountdownSeconds(nextPatch.autoSwitchCountdownSeconds)) {
    throw new Error("请输入 1–300 的整数秒数。");
  }
  if (Object.prototype.hasOwnProperty.call(nextPatch, "launchAtLogin")) {
    nextPatch.launchAtLogin = preferences.applyLaunchAtLogin(nextPatch.launchAtLogin === true);
  }
  let nextSettings = null;
  await indexStore.mutateIndex(async (index) => {
    const previous = JSON.stringify(preferences.normalizeSettings(index.settings));
    delete nextPatch.autoSwitchEnabledAt;
    if (Object.prototype.hasOwnProperty.call(nextPatch, "autoSwitchOnLimit")) {
      if (nextPatch.autoSwitchOnLimit === true && !index.settings.autoSwitchOnLimit) nextPatch.autoSwitchEnabledAt = Date.now();
      if (nextPatch.autoSwitchOnLimit !== true) nextPatch.autoSwitchEnabledAt = null;
    }
    index.settings = preferences.normalizeSettings({ ...index.settings, ...nextPatch });
    nextSettings = index.settings;
    return previous === JSON.stringify(index.settings) ? { write: false } : {};
  });
  const resetPolicyChanged = runtime.settings?.autoResetOnWeeklyLimit !== nextSettings?.autoResetOnWeeklyLimit;
  runtime.settings = preferences.normalizeSettings(nextSettings ?? runtime.settings);
  if (resetPolicyChanged) await runtime.autoRecovery?.invalidate();
  if (!runtime.autoRecovery && runtime.settings.autoSwitchOnLimit) await recoveryService.startAutoRecovery();
  else recoveryService.configureAutoRecovery();
  quotaRefresh.configureAutoQuotaRefresher();
  return appState.currentState();
}

async function syncLaunchAtLoginFromSettings() {
  const index = await indexStore.readIndex();
  const settings = preferences.normalizeSettings(index.settings);
  runtime.settings = settings;
  if (!platform.isMac) preferences.applyLaunchAtLogin(settings.launchAtLogin === true);
  return settings;
}

module.exports = {
  updateSettings,
  syncLaunchAtLoginFromSettings,
};
