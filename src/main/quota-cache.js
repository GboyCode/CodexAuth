const { createDesktopBridge } = require("../codex-desktop-bridge");
const { createLocalDataCache } = require("../quota/local-data-cache");

const localDataCache = createLocalDataCache();
const macQuotaCache = createLocalDataCache(60000);
const quotaDesktopBridge = createDesktopBridge();

module.exports = {
  localDataCache,
  macQuotaCache,
  quotaDesktopBridge,
};
