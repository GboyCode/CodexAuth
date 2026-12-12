const { createWidgetDock } = require("./widget-dock");
const { BrowserWindow, screen } = require("electron");
const path = require("node:path");
const platform = require("./config");
const geometry = require("./widget-geometry");
const navigation = require("./navigation");
const notifications = require("./notifications");
const locations = require("./paths");
const preferences = require("./preferences");
const runtime = require("./runtime");
const indexStore = require("./account-store");
const views = require("./views");

let widgetAlwaysOnTop = false;
let widgetManualSize = false;
let widgetAccountCount = geometry.WIDGET_MIN_ACCOUNT_ROWS;
let widgetResizeSession = null;
let widgetBoundsSaveTimer;
const dock = createWidgetDock({
  isPinned: () => widgetAlwaysOnTop,
  isResizing: () => widgetResizeSession !== null,
  widgetMaxHeightForBounds,
});

function widgetMaxHeightForBounds(bounds, accountCount = widgetAccountCount) {
  const workArea = screen.getDisplayMatching(bounds).workArea;
  const availableHeight = Math.max(geometry.WIDGET_MIN_HEIGHT, workArea.height - 16);
  return Math.max(
    geometry.WIDGET_MIN_HEIGHT,
    Math.min(geometry.widgetHeightForAccounts(accountCount), availableHeight)
  );
}

function defaultWidgetBounds() {
  const workArea = screen.getPrimaryDisplay().workArea;
  const width = geometry.WIDGET_WIDTH;
  const height = geometry.WIDGET_MIN_HEIGHT;
  return {
    x: Math.max(workArea.x + 12, workArea.x + workArea.width - width - 24),
    y: workArea.y + 72,
    width,
    height,
  };
}

function clampWidgetBoundsToDisplay(bounds) {
  const normalized = geometry.normalizeWidgetBounds(bounds);
  if (!normalized) return defaultWidgetBounds();
  const workArea = screen.getDisplayMatching(normalized).workArea;
  const width = Math.min(normalized.width, workArea.width);
  const height = Math.min(normalized.height, workArea.height);
  return {
    x: geometry.clamp(normalized.x, workArea.x, workArea.x + workArea.width - width),
    y: geometry.clamp(normalized.y, workArea.y, workArea.y + workArea.height - height),
    width,
    height,
  };
}

function currentWidgetBoundsForPersistence() {
  return dock.currentWidgetBoundsForPersistence();
}

async function saveWidgetBoundsNow() {
  const bounds = geometry.normalizeWidgetBounds(currentWidgetBoundsForPersistence());
  if (!bounds) return;
  const serializedBounds = JSON.stringify(bounds);
  widgetManualSize = true;
  runtime.settings = preferences.normalizeSettings({ ...(runtime.settings ?? preferences.defaultSettings()), widgetBounds: bounds });
  await indexStore.mutateIndex(async (index) => {
    const previousBounds = JSON.stringify(preferences.normalizeSettings(index.settings).widgetBounds);
    if (previousBounds === serializedBounds) return { write: false };
    index.settings = preferences.normalizeSettings({ ...index.settings, widgetBounds: bounds });
    return {};
  });
}

function scheduleWidgetBoundsSave(delayMs = 350) {
  if (!views.widgetWindow || views.widgetWindow.isDestroyed()) return;
  if (widgetBoundsSaveTimer) clearTimeout(widgetBoundsSaveTimer);
  widgetBoundsSaveTimer = setTimeout(() => {
    widgetBoundsSaveTimer = null;
    saveWidgetBoundsNow().catch(() => {});
  }, delayMs);
}

function createWidgetWindow() {
  if (platform.isMac) throw new Error("macOS uses the menu bar account panel.");
  if (views.widgetWindow && !views.widgetWindow.isDestroyed()) return views.widgetWindow;
  const savedBounds = geometry.normalizeWidgetBounds(runtime.settings?.widgetBounds);
  const bounds = clampWidgetBoundsToDisplay(savedBounds);
  const initialMaxHeight = Math.max(
    geometry.WIDGET_MIN_HEIGHT,
    screen.getDisplayMatching(bounds).workArea.height
  );
  if (savedBounds) widgetManualSize = true;
  views.widgetWindow = new BrowserWindow({
    width: bounds.width,
    height: bounds.height,
    minWidth: geometry.WIDGET_MIN_WIDTH,
    minHeight: geometry.WIDGET_MIN_HEIGHT,
    maxWidth: geometry.WIDGET_MAX_WIDTH,
    maxHeight: initialMaxHeight,
    x: bounds.x,
    y: bounds.y,
    title: "Codex Quick View",
    icon: locations.appIconPath(),
    frame: false,
    resizable: false,
    maximizable: false,
    minimizable: false,
    alwaysOnTop: widgetAlwaysOnTop,
    movable: !widgetAlwaysOnTop,
    skipTaskbar: true,
    transparent: true,
    backgroundColor: "#00000000",
    webPreferences: {
      preload: path.join(__dirname, "..", "preload.js"),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      webSecurity: true,
    },
  });
  navigation.hardenWindowNavigation(views.widgetWindow);
  views.widgetWindow.setVisibleOnAllWorkspaces(widgetAlwaysOnTop, { visibleOnFullScreen: false });
  views.widgetWindow.on("close", (event) => {
    if (runtime.isQuitting) return;
    event.preventDefault();
    views.widgetWindow.hide();
  });
  views.widgetWindow.on("move", () => {
    dock.scheduleWidgetDockCheck();
    scheduleWidgetBoundsSave();
  });
  views.widgetWindow.on("moved", () => {
    dock.scheduleWidgetDockCheck();
    scheduleWidgetBoundsSave(120);
  });
  views.widgetWindow.on("resize", () => scheduleWidgetBoundsSave());
  views.widgetWindow.on("show", () => notifications.requestTrayUpdate().catch(() => {}));
  views.widgetWindow.on("hide", () => notifications.requestTrayUpdate().catch(() => {}));
  views.widgetWindow.loadFile(path.join(__dirname, "..", "ui", "widget.html"));
  return views.widgetWindow;
}

function setWidgetTopmost(pinned) {
  widgetAlwaysOnTop = pinned === true;
  const win = createWidgetWindow();
  if (widgetAlwaysOnTop) {
    if (widgetResizeSession) finishWidgetResize();
    dock.resetForPin();
  }
  win.setMovable(!widgetAlwaysOnTop);
  win.setAlwaysOnTop(widgetAlwaysOnTop);
  win.setVisibleOnAllWorkspaces(widgetAlwaysOnTop, { visibleOnFullScreen: false });
  if (!widgetAlwaysOnTop) dock.scheduleWidgetDockCheck();
  return { ok: true, pinned: widgetAlwaysOnTop };
}

function resizeWidgetForAccounts(accountCount) {
  if (!views.widgetWindow || views.widgetWindow.isDestroyed()) return { ok: false };
  const numericCount = Number(accountCount);
  widgetAccountCount = Number.isFinite(numericCount) ? Math.max(0, Math.floor(numericCount)) : 0;
  const bounds = currentWidgetBoundsForPersistence();
  const maxHeight = widgetMaxHeightForBounds(bounds);
  const nextHeight = widgetManualSize ? Math.min(bounds.height, maxHeight) : geometry.WIDGET_MIN_HEIGHT;
  const display = screen.getDisplayMatching(bounds);
  const workArea = display.workArea;
  const maxY = workArea.y + workArea.height - nextHeight - 8;
  const nextY = Math.max(workArea.y + 8, Math.min(bounds.y, maxY));
  const nextBounds = {
    x: bounds.x,
    y: nextY,
    width: widgetManualSize ? bounds.width : geometry.WIDGET_WIDTH,
    height: nextHeight,
  };
  views.widgetWindow.setMaximumSize(geometry.WIDGET_MAX_WIDTH, maxHeight);
  if (widgetResizeSession) return { ok: true, height: bounds.height, maxHeight, skipped: true };
  dock.applyBounds(bounds, nextBounds);
  return { ok: true, height: nextHeight, maxHeight };
}

function resizeWidgetBoundsFromSession(session) {
  const direction = String(session?.edge || "");
  if (!session || !direction) return null;
  const cursor = screen.getCursorScreenPoint();
  const dx = cursor.x - session.startCursor.x;
  const dy = cursor.y - session.startCursor.y;
  const start = session.startBounds;
  const maxHeight = widgetMaxHeightForBounds(start);
  let left = start.x;
  let top = start.y;
  let right = start.x + start.width;
  let bottom = start.y + start.height;

  if (direction.includes("e")) right += dx;
  if (direction.includes("s")) bottom += dy;
  if (direction.includes("w")) left += dx;
  if (direction.includes("n")) top += dy;

  if (right - left < geometry.WIDGET_MIN_WIDTH) {
    if (direction.includes("w")) left = right - geometry.WIDGET_MIN_WIDTH;
    else right = left + geometry.WIDGET_MIN_WIDTH;
  }
  if (bottom - top < geometry.WIDGET_MIN_HEIGHT) {
    if (direction.includes("n")) top = bottom - geometry.WIDGET_MIN_HEIGHT;
    else bottom = top + geometry.WIDGET_MIN_HEIGHT;
  }
  if (right - left > geometry.WIDGET_MAX_WIDTH) {
    if (direction.includes("w")) left = right - geometry.WIDGET_MAX_WIDTH;
    else right = left + geometry.WIDGET_MAX_WIDTH;
  }
  if (bottom - top > maxHeight) {
    if (direction.includes("n")) top = bottom - maxHeight;
    else bottom = top + maxHeight;
  }

  const display = screen.getDisplayMatching(start);
  const workArea = display.workArea;
  const width = geometry.clamp(right - left, geometry.WIDGET_MIN_WIDTH, geometry.WIDGET_MAX_WIDTH);
  const height = geometry.clamp(bottom - top, geometry.WIDGET_MIN_HEIGHT, maxHeight);
  const x = geometry.clamp(left, workArea.x, workArea.x + workArea.width - width);
  const y = geometry.clamp(top, workArea.y, workArea.y + workArea.height - height);
  return { x, y, width, height };
}

function startWidgetResize(edge) {
  if (widgetAlwaysOnTop) return { ok: false, reason: "pinned" };
  if (!views.widgetWindow || views.widgetWindow.isDestroyed()) return { ok: false };
  const direction = String(edge || "");
  if (!geometry.VALID_RESIZE_EDGES.has(direction)) return { ok: false };

  dock.expandWidgetDock();
  widgetManualSize = true;
  widgetResizeSession = {
    edge: direction,
    startBounds: views.widgetWindow.getBounds(),
    startCursor: screen.getCursorScreenPoint(),
  };
  return { ok: true, bounds: widgetResizeSession.startBounds };
}

function updateWidgetResize() {
  if (widgetAlwaysOnTop) return { ok: false, reason: "pinned" };
  if (!views.widgetWindow || views.widgetWindow.isDestroyed()) return { ok: false };
  if (!widgetResizeSession) return { ok: true, bounds: views.widgetWindow.getBounds() };
  const nextBounds = resizeWidgetBoundsFromSession(widgetResizeSession);
  if (!nextBounds) return { ok: false };
  views.widgetWindow.setBounds(nextBounds, false);
  return { ok: true, bounds: nextBounds };
}

function finishWidgetResize() {
  const bounds = views.widgetWindow && !views.widgetWindow.isDestroyed() ? views.widgetWindow.getBounds() : null;
  widgetResizeSession = null;
  dock.afterResize(bounds);
  scheduleWidgetBoundsSave(120);
  return { ok: true, bounds };
}

function dispose() {
  if (widgetBoundsSaveTimer) {
    clearTimeout(widgetBoundsSaveTimer);
    widgetBoundsSaveTimer = null;
    saveWidgetBoundsNow().catch(() => {});
  }
  dock.clearWidgetDockTimers();
}

module.exports = {
  get widgetAlwaysOnTop() { return widgetAlwaysOnTop; },
  clampWidgetBoundsToDisplay,
  currentWidgetBoundsForPersistence,
  createWidgetWindow,
  setWidgetTopmost,
  resizeWidgetForAccounts,
  clearWidgetDockTimers: dock.clearWidgetDockTimers,
  expandWidgetDock: dock.expandWidgetDock,
  collapseWidgetToDock: dock.collapseWidgetToDock,
  startWidgetResize,
  updateWidgetResize,
  finishWidgetResize,
  handleWidgetPointerEnter: dock.handleWidgetPointerEnter,
  handleWidgetPointerLeave: dock.handleWidgetPointerLeave,
  dispose,
};
