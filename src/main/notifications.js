const views = require("./views");

let refreshTray = null;
let pending = null;
let dirty = false;
let needsMenu = false;

function bindTray(refresh) {
  refreshTray = refresh;
}

// Broadcast to the renderers immediately, but merge overlapping menu rebuilds.
// A change during an in-flight read always gets a trailing refresh.
function requestTrayUpdate(quotaOnly = false) {
  needsMenu ||= !quotaOnly;
  dirty = true;
  pending ??= Promise.resolve().then(async () => {
    try {
      while (dirty && refreshTray) {
        dirty = false;
        const onlyQuota = !needsMenu;
        needsMenu = false;
        await refreshTray(onlyQuota);
      }
    } finally {
      pending = null;
    }
  });
  return pending;
}

function broadcastStateChanged(payload = { scope: "accounts" }) {
  const message = payload && typeof payload === "object" ? payload : { scope: "accounts" };
  for (const win of [views.mainWindow, views.widgetWindow, views.recoveryCountdownWindow, views.macTrayPanel?.getWindow()]) {
    if (win && !win.isDestroyed()) {
      win.webContents.send("state:changed", message);
    }
  }
  if (message.scope !== "account-quota") requestTrayUpdate(message.scope === "quota").catch(() => {});
}

module.exports = {
  broadcastStateChanged,
  bindTray,
  requestTrayUpdate,
};
