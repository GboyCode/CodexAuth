const { shell, session: electronSession } = require("electron");
const path = require("node:path");
const locations = require("./paths");

async function openPath(targetPath) {
  const resolved = path.resolve(String(targetPath || ""));
  const allowedRoots = [locations.storeRoot(), locations.codexDir()].map((root) => path.resolve(root));
  const isAllowed = allowedRoots.some((root) => {
    const relative = path.relative(root, resolved);
    return relative === "" || (!relative.startsWith("..") && !path.isAbsolute(relative));
  });
  if (!isAllowed) {
    throw new Error("Path is outside allowed local app folders.");
  }
  await shell.openPath(resolved);
  return { ok: true };
}

function installNetworkGuards() {
  const filter = { urls: ["http://*/*", "https://*/*", "ws://*/*", "wss://*/*"] };
  electronSession.defaultSession.webRequest.onBeforeRequest(filter, (_details, callback) => {
    callback({ cancel: true });
  });
}

function hardenWindowNavigation(win) {
  win.webContents.setWindowOpenHandler(() => ({ action: "deny" }));
  win.webContents.on("will-navigate", (event, url) => {
    if (!String(url).startsWith("file://")) event.preventDefault();
  });
}

async function openAppLink(link) {
  const urls = { website: "https://codexauth.toagi.cc", github: "https://github.com/GboyCode/CodexAuth", developer: "https://ryanlin.me/assets/contact/wechat-qr.png" };
  if (typeof link !== "string" || !Object.hasOwn(urls, link)) throw new Error("不支持的项目链接。");
  await shell.openExternal(urls[link]);
  return { ok: true };
}

module.exports = {
  openPath,
  installNetworkGuards,
  hardenWindowNavigation,
  openAppLink,
};
