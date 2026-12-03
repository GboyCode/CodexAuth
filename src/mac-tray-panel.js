const path = require("node:path");

function panelBounds(anchor, workArea, contentHeight = 400) {
  const width = Math.min(320, workArea.width);
  const y = Math.min(workArea.y + workArea.height - 1, Math.max(workArea.y, anchor.y + anchor.height + 6));
  const height = Math.max(1, Math.min(contentHeight, workArea.y + workArea.height - y - 8));
  return {
    x: Math.round(Math.max(workArea.x, Math.min(anchor.x + anchor.width / 2 - width / 2, workArea.x + workArea.width - width))),
    y: Math.round(y),
    width, height,
  };
}

function createMacTrayPanel({ BrowserWindow, screen, tray, hardenWindow, prefersReducedMotion = () => false, activate = () => {} }) {
  let win = null;
  let loaded = null;
  let requested = false;
  let contentHeight = 400;
  let hideTimer = null;
  let opening = false;
  let openingTimer = null;
  let modalDepth = 0;
  function clearOpeningTimer() {
    if (openingTimer) { clearTimeout(openingTimer); openingTimer = null; }
  }
  function fitHeight(height) {
    if (!Number.isFinite(height) || height < 200 || height > 100000) return;
    contentHeight = Math.ceil(height);
    if (!win || win.isDestroyed()) return;
    const anchor = tray.getBounds();
    const bounds = panelBounds(anchor, screen.getDisplayMatching(anchor).workArea, contentHeight);
    win.setBounds(bounds);
    return bounds;
  }
  function hide() {
    requested = false;
    opening = false;
    clearOpeningTimer();
    if (!win || win.isDestroyed() || hideTimer) return;
    win.webContents.send("mac-panel:visibility", { visible: false });
    if (prefersReducedMotion()) { win.hide(); return; }
    hideTimer = setTimeout(() => {
      hideTimer = null;
      if (!requested && win && !win.isDestroyed()) win.hide();
    }, 140);
    hideTimer.unref?.();
  }
  async function show() {
    requested = true;
    if (hideTimer) { clearTimeout(hideTimer); hideTimer = null; }
    if (!win || win.isDestroyed()) {
      win = new BrowserWindow({
        width: 320, height: contentHeight, show: false, frame: false,
        movable: false, resizable: false, minimizable: false,
        maximizable: false, fullscreenable: false, skipTaskbar: true,
        // A nonactivating NSPanel may never acquire the key-window focus needed
        // for blur dismissal. Use a focusable transient window instead.
        focusable: true, alwaysOnTop: true, transparent: true, hasShadow: false,
        // Match the v0.1.88 transparent widget; don't add a second native white
        // material behind the CSS background controlled by the opacity slider.
        backgroundColor: "#00000000",
        webPreferences: { preload: path.join(__dirname, "preload.js"),
          contextIsolation: true, nodeIntegration: false, sandbox: true, webSecurity: true },
      });
      hardenWindow(win);
      win.on("show", () => {
        opening = false;
        clearOpeningTimer();
        if (requested) {
          if (typeof win.isFocused === "function" && !win.isFocused()) activate();
          win.focus();
          // AppKit restores the previous first responder while ordering in.
          // Reset renderer focus after that native restoration has completed.
          win.webContents.send("mac-panel:visibility", { visible: true });
        }
      });
      win.on("focus", () => {
        if (requested && opening) {
          // On reopen, AppKit may emit focus without a second show event;
          // reset renderer focus once native key-window activation completes.
          win.webContents.send("mac-panel:visibility", { visible: true });
        }
      });
      win.on("blur", () => {
        // AppKit can briefly focus/blur while ordering an accessory window in,
        // before its native show event. This isn't an outside click.
        if (opening) return;
        // Keep the panel open while a child modal dialog (e.g. update prompt) owns focus.
        if (modalDepth > 0 || (typeof win.getChildWindows === "function" && win.getChildWindows().length > 0)) return;
        // Clicking the status item also blurs the panel. Let its click handler
        // toggle it, otherwise that click would immediately reopen the panel.
        const point = screen.getCursorScreenPoint();
        const anchor = tray.getBounds();
        if (point.x >= anchor.x && point.x < anchor.x + anchor.width
          && point.y >= anchor.y && point.y < anchor.y + anchor.height) return;
        hide();
      });
      loaded = win.loadFile(path.join(__dirname, "ui", "widget.html"));
    }
    await loaded;
    if (!requested || win.isDestroyed()) return;
    const anchor = tray.getBounds();
    win.setBounds(panelBounds(anchor, screen.getDisplayMatching(anchor).workArea, contentHeight));
    win.webContents.send("mac-panel:visibility", { visible: true });
    win.webContents.send("state:changed", { scope: "accounts" });
    opening = !win.isVisible();
    clearOpeningTimer();
    if (opening) {
      openingTimer = setTimeout(() => {
        openingTimer = null;
        if (!opening) return;
        opening = false;
        if (requested && win && !win.isDestroyed()) {
          if (typeof win.isFocused === "function" && !win.isFocused()) { activate(); win.focus(); }
          win.webContents.send("mac-panel:visibility", { visible: true });
        }
      }, 250);
      openingTimer.unref?.();
    }
    // Explicit status-item activation must also activate NSApplication when
    // returning from another app, before asking its window to become key.
    activate();
    win.show();
    win.focus();
  }
  async function withModal(task) {
    modalDepth++;
    if (hideTimer) { clearTimeout(hideTimer); hideTimer = null; }
    try {
      return await task();
    } finally {
      modalDepth = Math.max(0, modalDepth - 1);
    }
  }
  return {
    show, hide, fitHeight, withModal,
    toggle: () => requested ? hide() : show(),
    getWindow: () => win && !win.isDestroyed() ? win : null,
  };
}

module.exports = { createMacTrayPanel, panelBounds };
