const views = require("./views");

let refreshTray = null;
let pending = null;
let dirty = false;

function bindTray(refresh) {
  refreshTray = refresh;
}

// Broadcast to the renderers immediately, but merge overlapping menu rebuilds.
// A change during an in-flight read always gets a trailing refresh.
function requestTrayUpdate() {
  dirty = true;
  pending ??= Promise.resolve().then(async () => {
    try {
      while (dirty && refreshTray) {
        dirty = false;
        await refreshTray();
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
  requestTrayUpdate().catch(() => {});
}

module.exports = {
  broadcastStateChanged,
  bindTray,
  requestTrayUpdate,
};
