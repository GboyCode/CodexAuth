const APP_NAME = "CodexAuth Switch";
const APP_ID = "local.codexauth.switch";
const STARTUP_ARG = "--codexauth-startup";
const STORE_DIR_NAME = "codex-auth-switcher";
const STORE_VERSION = 1;
const isWindows = process.platform === "win32";
const isMac = process.platform === "darwin";

module.exports = {
  APP_NAME,
  APP_ID,
  STARTUP_ARG,
  STORE_DIR_NAME,
  STORE_VERSION,
  isWindows,
  isMac,
};
