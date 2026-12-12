// Load the real CommonJS entry point with a stub Electron host. Never start the
// application, access the user's store, or register real OS event handlers.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { EventEmitter } = require("node:events");
const root = path.resolve(__dirname, "../src");
const app = Object.assign(new EventEmitter(), { requestSingleInstanceLock: () => false, quit() {} });
const powerMonitor = new EventEmitter();
const handlers = new Map();
const ipcMain = {
  handle(channel, handler) {
    assert.equal(typeof handler, "function", channel);
    assert.ok(!handlers.has(channel), "Duplicate IPC handler " + channel);
    handlers.set(channel, handler);
  },
};
const area = { x: 0, y: 0, width: 1280, height: 900 };
const screen = { getDisplayMatching: () => ({ workArea: area }), getCursorScreenPoint: () => ({ x: 100, y: 100 }) };
const electron = require.resolve("electron");
require.cache[electron] = { id: electron, filename: electron, loaded: true, exports: { app, ipcMain, screen, powerMonitor } };
require("../src/main.js");

// Fail on circular module references and missing exports, including conditional
// code paths for the other operating system.
const visited = new Set(), active = new Set();
function visit(file) {
  assert.ok(!active.has(file), "Main process cycle at " + file);
  if (visited.has(file)) return;
  active.add(file);
  const source = fs.readFileSync(file, "utf8");
  for (const child of require.cache[file].children) {
    if (path.dirname(child.filename) === path.join(root, "main")) visit(child.filename);
  }
  for (const [, alias, request] of source.matchAll(/^const (\w+) = require\("(\.\/[^"]+)"\);/gm)) {
    const dependency = require.resolve(path.resolve(path.dirname(file), request));
    const api = require(dependency);
    for (const [, name] of source.matchAll(new RegExp("\\b" + alias + "\\.(\\w+)", "g"))) {
      assert.ok(Object.hasOwn(api, name), path.basename(file) + " references missing " + alias + "." + name);
    }
  }
  active.delete(file);
  visited.add(file);
}
visit(path.join(root, "main.js"));
for (const name of fs.readdirSync(path.join(root, "main"))) {
  if (name.endsWith(".js")) assert.ok(visited.has(path.join(root, "main", name)), "Unreachable module " + name);
}

require("../src/main/ipc").registerIpc();
for (const file of ["preload.js", "recovery-countdown-preload.js"]) {
  for (const [, channel] of fs.readFileSync(path.join(root, file), "utf8").matchAll(/ipcRenderer\.invoke\("([^"]+)"/g)) {
    assert.ok(handlers.has(channel), "No handler for " + channel);
  }
}

// Docking and pinning must preserve the expanded position and stop pointer polling.
const views = require("../src/main/views");
const widget = require("../src/main/widget");
let bounds = { x: 0, y: 100, width: 340, height: 464 };
views.widgetWindow = {
  getBounds: () => bounds, setBounds: next => { bounds = next; },
  isDestroyed: () => false, isVisible: () => true, setMinimumSize() {},
  webContents: { send() {} }, setAlwaysOnTop() {}, setMovable() {}, setVisibleOnAllWorkspaces() {},
};
const timers = new Set();
global.setInterval = global.setTimeout = () => { const id = {}; timers.add(id); return id; };
global.clearInterval = global.clearTimeout = id => timers.delete(id);
const dock = require("../src/main/widget-dock").createWidgetDock({
  isPinned: () => false, isResizing: () => false, widgetMaxHeightForBounds: () => 600,
});
assert.equal(dock.collapseWidgetToDock().edge, "left");
assert.ok(bounds.x < 0);
assert.equal(dock.currentWidgetBoundsForPersistence().x, 0);
dock.resetForPin();
assert.equal(bounds.x, 0);
assert.equal(timers.size, 0);

const refresh = require("../src/main/quota-refresh");
refresh.startTokenKeepAlive();
refresh.startTokenKeepAlive();
assert.equal(powerMonitor.listenerCount("resume"), 1);
assert.equal(powerMonitor.listenerCount("unlock-screen"), 1);
powerMonitor.emit("resume");
require("../src/main/updates").scheduleStartupUpdateCheck();
assert.ok(timers.size > 0);
app.emit("before-quit", {});
assert.equal(powerMonitor.listenerCount("resume"), 0);
assert.equal(powerMonitor.listenerCount("unlock-screen"), 0);
assert.equal(timers.size, 0);
assert.equal(widget.widgetAlwaysOnTop, false);
console.log("Main modules passed:", visited.size - 1, "modules,", handlers.size, "IPC handlers, dock and shutdown cleanup.");

(async () => {
  const notifications = require("../src/main/notifications");
  let reads = 0;
  notifications.bindTray(async () => {
    reads++;
    if (reads === 1) notifications.requestTrayUpdate();
  });
  const refresh = notifications.requestTrayUpdate();
  assert.equal(refresh, notifications.requestTrayUpdate());
  await refresh;
  assert.equal(reads, 2, "overlapping menu updates use a single trailing refresh");
  notifications.bindTray(null);
})().catch(error => { console.error(error); process.exitCode = 1; });
