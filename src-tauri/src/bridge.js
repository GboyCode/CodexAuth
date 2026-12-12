// Injected before the first page script. The Rust command authorizes each
// request again using the caller's native webview label.
(() => {
  document.addEventListener("DOMContentLoaded", () =>
    document.documentElement.classList.remove("custom-titlebar"),
  );
  const listeners = new Map();
  const invoke = (op, ...args) =>
    window.__TAURI_INTERNALS__.invoke("bridge", { op, args }).catch((e) => {
      throw new Error(typeof e === "string" ? e : "本机操作未完成。");
    });
  const listen = (event) => (fn) => {
    let set = listeners.get(event);
    if (!set) listeners.set(event, (set = new Set()));
    set.add(fn);
    return () => set.delete(fn);
  };
  Object.defineProperty(window, "__codexEvent", {
    value: (event, data) => {
      for (const fn of listeners.get(event) ?? []) fn(data);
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
  window.codexMessage = {
    ready: () => invoke("message:ready"),
    present: (h) => invoke("message:present", h),
    choose: (id) => invoke("message:choose", id),
    drag: (phase) => {
      if (phase === "start") invoke("window:drag");
    },
  };
  document.addEventListener("pointerdown", (e) => {
    if (e.button || e.target.closest("button,a,input,.account-row")) return;
    if (
      e.target.closest("body:not(.mac-tray-panel):not(.pinned) .widget-head") ||
      (location.pathname.endsWith("recovery-countdown.html") && e.target.closest("main"))
    )
      invoke("window:drag");
  });
})();
