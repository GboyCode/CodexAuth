const { app } = require("electron");
const { QUOTA_MODE_LOCAL } = require("../quota/constants");
const { normalizeLanguage } = require("../ui/i18n");
const { DEFAULT_COUNTDOWN_SECONDS, normalizeCountdownSeconds, normalizeCountdownPosition } = require("../recovery-countdown");
const platform = require("./config");
const geometry = require("./widget-geometry");

const macLogin = require("../mac-login").createMacLogin(app);

function defaultSettings() {
  return {
    language: "zh-CN",
    quotaMode: QUOTA_MODE_LOCAL,
    launchAtLogin: false,
    restartAfterSwitch: true,
    autoRefreshQuota: true,
    tokenKeepAlive: true,
    autoSwitchOnLimit: false,
    autoSwitchCountdownSeconds: DEFAULT_COUNTDOWN_SECONDS,
    autoResetOnWeeklyLimit: false,
    autoSwitchEnabledAt: null,
    widgetBounds: null,
    recoveryCountdownPosition: null,
  };
}

function normalizeSettings(settings) {
  const normalized = {
    ...defaultSettings(),
    ...settings,
    quotaMode: QUOTA_MODE_LOCAL,
  };
  return {
    ...normalized,
    language: normalizeLanguage(normalized.language),
    launchAtLogin: normalized.launchAtLogin === true,
    restartAfterSwitch: normalized.restartAfterSwitch !== false,
    autoRefreshQuota: normalized.autoRefreshQuota !== false,
    tokenKeepAlive: normalized.tokenKeepAlive !== false,
    autoSwitchOnLimit: normalized.autoSwitchOnLimit === true,
    autoSwitchCountdownSeconds: normalizeCountdownSeconds(normalized.autoSwitchCountdownSeconds),
    autoResetOnWeeklyLimit: normalized.autoResetOnWeeklyLimit === true,
    autoSwitchEnabledAt: Number.isFinite(normalized.autoSwitchEnabledAt) ? normalized.autoSwitchEnabledAt : null,
    widgetBounds: geometry.normalizeWidgetBounds(normalized.widgetBounds),
    recoveryCountdownPosition: normalizeCountdownPosition(normalized.recoveryCountdownPosition),
  };
}

function loginItemIdentityOptions() {
  const args = app.isPackaged ? [platform.STARTUP_ARG] : [app.getAppPath(), platform.STARTUP_ARG];
  const options = {
    name: platform.APP_NAME,
    path: process.execPath,
    args,
  };
  return options;
}

function applyLaunchAtLogin(enabled) {
  if (platform.isMac) {
    const item = macLogin.set(enabled);
    return item.enabled || item.pending;
  }
  const openAtLogin = enabled === true;
  app.setLoginItemSettings({
    ...loginItemIdentityOptions(),
    openAtLogin,
    openAsHidden: true,
  });
  return openAtLogin;
}

function hasStartupArg(argv = process.argv) {
  return Array.isArray(argv) && argv.includes(platform.STARTUP_ARG);
}

function wasOpenedFromLoginItem() {
  if (hasStartupArg()) return true;
  try {
    if (platform.isMac) return macLogin.read().openedAtLogin;
    const loginSettings = app.getLoginItemSettings(loginItemIdentityOptions());
    return loginSettings.wasOpenedAtLogin === true || loginSettings.wasOpenedAsHidden === true;
  } catch {
    return false;
  }
}

function shouldStartWithWidgetOnly(settings) {
  return settings?.launchAtLogin === true && wasOpenedFromLoginItem();
}

function normalizeSettingsForState(settings) {
  if (platform.isMac) {
    const item = macLogin.read();
    return { ...normalizeSettings(settings), launchAtLogin: item.enabled || item.pending, launchAtLoginStatus: item.status };
  }
  return normalizeSettings(settings);
}

module.exports = {
  defaultSettings,
  normalizeSettings,
  applyLaunchAtLogin,
  hasStartupArg,
  wasOpenedFromLoginItem,
  shouldStartWithWidgetOnly,
  normalizeSettingsForState,
};
