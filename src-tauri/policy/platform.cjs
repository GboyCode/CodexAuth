const { native, task, env } = require("./runtime.cjs");
const { emitter } = require("./processes.cjs");
const { safeStorage } = require("./vault.cjs");
const app = {
  getVersion: () => env.version,
  getPath: (name) => env[name],
  isPackaged: env.packaged,
  getLoginItemSettings: () => native("autostart"),
  setLoginItemSettings: (opts) => native("autostart", opts.openAtLogin),
  getAppPath: () => env.appData,
};
const dialog = {
  showSaveDialog: (_, opts) => task("pick", "save", opts.title, opts.defaultPath),
  showOpenDialog: (_, opts) =>
    task("pick", opts.properties.includes("openDirectory") ? "directory" : "files", opts.title),
};
const shell = { openExternal: (url) => task("open", url), openPath: (path) => task("folder", path) };
const powerMonitor = emitter();
powerMonitor.removeListener = () => {};
const BrowserWindow = { fromWebContents: (sender) => sender };
module.exports = { app, safeStorage, dialog, shell, powerMonitor, BrowserWindow };
