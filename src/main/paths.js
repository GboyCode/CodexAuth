const { app } = require("electron");
const fsSync = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { resolveCodexHome } = require("../codex-config");
const { credentialFileExtension } = require("../platform-support");
const platform = require("./config");

let selectedLogsDb = null;
let selectedLogsDbAt = 0;

function codexDir() {
  return resolveCodexHome(process.env, os.homedir());
}

function authPath() {
  return path.join(codexDir(), "auth.json");
}

function installationIdPath() {
  return path.join(codexDir(), "installation_id");
}

function codexConfigPath() {
  return path.join(codexDir(), "config.toml");
}

function sessionsDir() {
  return path.join(codexDir(), "sessions");
}

function logsDbPath() {
  if (selectedLogsDb && Date.now() - selectedLogsDbAt < 30000) return selectedLogsDb;
  try {
    const names = fsSync.readdirSync(codexDir()).filter((name) => /^logs_\d+\.sqlite$/.test(name));
    names.sort((a,b) => Number(b.match(/\d+/)[0]) - Number(a.match(/\d+/)[0]));
    selectedLogsDb = path.join(codexDir(), names[0] ?? "logs_2.sqlite");
  } catch { selectedLogsDb = path.join(codexDir(), "logs_2.sqlite"); }
  selectedLogsDbAt = Date.now();
  return selectedLogsDb;
}

function logsDbWalPath() {
  return `${logsDbPath()}-wal`;
}

function storeRoot() {
  return path.join(app.getPath("appData"), platform.STORE_DIR_NAME);
}

function indexPath() {
  return path.join(storeRoot(), "accounts.json");
}

function accountsDir() {
  return path.join(storeRoot(), "accounts");
}

function accountBlobPath(id) {
  return path.join(accountsDir(), `${id}.${credentialFileExtension()}`);
}

function backupsDir() {
  return path.join(storeRoot(), "backups");
}

function appIconPngPath() {
  return path.join(__dirname, "..", "ui", "assets", "codex-color.png");
}

function appIconIcoPath() {
  return path.join(__dirname, "..", "ui", "assets", "codex-color.ico");
}

function appIconPath() {
  return platform.isWindows ? appIconIcoPath() : appIconPngPath();
}

function trayIconIcoPath() {
  return path.join(__dirname, "..", "ui", "assets", "codex-color-tray.ico");
}

module.exports = {
  codexDir,
  authPath,
  installationIdPath,
  codexConfigPath,
  sessionsDir,
  logsDbPath,
  logsDbWalPath,
  storeRoot,
  indexPath,
  accountsDir,
  accountBlobPath,
  backupsDir,
  appIconPngPath,
  appIconPath,
  trayIconIcoPath,
};
