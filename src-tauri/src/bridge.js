// Injected before the first page script. The Rust command authorizes each
// request again using the caller's native webview label.
(() => {
  // Seed before panel/context.mjs reads the privacy setting on first render.
  let pendingProvider = null;
  let pendingSettings = false;
  try {
    for (const [key, value] of Object.entries(__PREFERENCES__)) {
      if (key === "__openSettings") {
        pendingSettings = value === true;
        continue;
      }
      if (key === "__initialProvider") {
        if (value === "codex" || value === "gravity") pendingProvider = value;
        continue;
      }
      // Native settings own the UI language. Electron display preferences only fill gaps.
      const saved = localStorage.getItem(key);
      if (saved === null || (key === "codexauth.language" && saved !== value)) localStorage.setItem(key, value);
    }
  } catch { /* The UI can still use its defaults when storage is disabled. */ }
  const listeners = new Map();
  const invoke = (op, ...args) =>
    window.__TAURI_INTERNALS__.invoke("bridge", { op, args }).catch((e) => {
      throw new Error(typeof e === "string" ? e : "本机操作未完成。");
    });
  const listen = (event) => (fn) => {
    let set = listeners.get(event);
    if (!set) listeners.set(event, (set = new Set()));
    set.add(fn);
    if (event === "state:changed" && pendingProvider) {
      const provider = pendingProvider;
      pendingProvider = null;
      queueMicrotask(() => fn({ scope: "provider", provider }));
    }
    if (event === "state:changed" && pendingSettings) {
      pendingSettings = false;
      queueMicrotask(() => fn({ scope: "open-settings" }));
    }
    return () => set.delete(fn);
  };
  Object.defineProperty(window, "__codexEvent", {
    value: (event, data) => {
      const set = listeners.get(event);
      if (!set?.size && event === "state:changed" && data?.scope === "open-settings") {
        pendingSettings = true;
        return;
      }
      if (
        (!set || !set.size) &&
        event === "state:changed" &&
        data?.scope === "provider" &&
        (data.provider === "codex" || data.provider === "gravity")
      ) {
        pendingProvider = data.provider;
        return;
      }
      for (const fn of set ?? []) fn(data);
    },
  });
  const api = {
    platform: "__PLATFORM__",
    onStateChanged: listen("state:changed"),
    onMacPanelVisibility: listen("mac-panel:visibility"),
    onRecoveryCountdown: listen("recovery-countdown:changed"),
    onWidgetDockHint: listen("widget:dock-hint"),
  };
  for (const [key, op] of Object.entries(__CHANNELS__)) api[key] = (...args) => invoke(op, ...args);
  Object.defineProperty(window, "codexAuth", { value: Object.freeze(api) });
  if (api.platform === "win32") document.addEventListener("DOMContentLoaded", () => {
    const bar = document.querySelector(".window-titlebar");
    if (!bar) return;
    const maximize = document.getElementById("windowMaximize");
    const restore = document.getElementById("windowRestore");
    let frame;
    const sync = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(async () => {
        const maximized = await invoke("window:is-maximized");
        maximize.hidden = maximized;
        restore.hidden = !maximized;
      });
    };
    const toggle = () => invoke("window:toggle-maximize").then(sync);
    // Native dragging sends a caption press to Windows. Keep clicks entirely
    // in the webview until the pointer actually moves with the button held.
    let press = null;
    bar.addEventListener("pointerdown", (event) => {
      if (!event.isPrimary || event.button !== 0) return;
      event.preventDefault();
      bar.setPointerCapture(event.pointerId);
      press = { id: event.pointerId, x: event.clientX, y: event.clientY };
    });
    bar.addEventListener("pointermove", (event) => {
      if (press?.id !== event.pointerId || !(event.buttons & 1)) return;
      if (Math.hypot(event.clientX - press.x, event.clientY - press.y) < 4) return;
      press = null;
      bar.releasePointerCapture(event.pointerId);
      invoke("window:drag");
    });
    bar.addEventListener("lostpointercapture", (event) => {
      if (press?.id === event.pointerId) press = null;
    });
    bar.addEventListener("dblclick", (event) => event.preventDefault());
    document.getElementById("windowMinimize").onclick = () => invoke("window:minimize");
    document.getElementById("windowClose").onclick = () => invoke("window:hide-main");
    maximize.onclick = restore.onclick = toggle;
    window.addEventListener("resize", sync);
    sync();
  });
  window.codexMessage = {
    ready: () => invoke("message:ready"),
    present: (h) => invoke("message:present", h),
    choose: (id) => invoke("message:choose", id),
    drag: (phase) => {
      if (phase === "start") invoke("window:drag");
    },
  };
  document.addEventListener("pointerdown", (e) => {
    if (e.button || e.detail > 1 || e.target.closest("button,a,input,.account-row")) return;
    if (
      e.target.closest("body:not(.mac-tray-panel):not(.pinned) .widget-head") ||
      (location.pathname.endsWith("recovery-countdown.html") && e.target.closest("main"))
    )
      invoke("window:drag");
  });
  document.addEventListener("dblclick", (e) => {
    if (e.target.closest(".widget-head")) e.preventDefault();
  });
})();
