import { api, t } from "../shared/ui.mjs";
import { els, isMacPanel, showToast, widgetState } from "./context.mjs";

const OPACITY_KEY = "codex-auth-widget-opacity";
let resizeDrag = null;
let resizeFrame = null;
let restartConfirmTimer = null;
export let restartArmed = false;

function setDockHint(payload) {
  if (!els.dockCollapseBtn) return;
  if (!payload?.available || document.body.classList.contains("pinned")) {
    els.dockCollapseBtn.hidden = true;
    return;
  }

  els.dockCollapseIcon.textContent = payload.side === "left" ? "<" : ">";
  els.dockCollapseBtn.hidden = false;
}

function clampNumber(value, min, max) {
  const number = Number(value);
  if (!Number.isFinite(number)) return max;
  return Math.max(min, Math.min(max, number));
}

function applyWidgetOpacity(value) {
  const percent = Math.round(clampNumber(value, 0, 100));
  const alpha = percent / 100;
  const controlAlpha = Math.max(0.9, Math.min(0.98, alpha - 0.02));
  document.documentElement.style.setProperty("--widget-alpha", alpha.toFixed(2));
  document.documentElement.style.setProperty("--panel-alpha", alpha.toFixed(2));
  document.documentElement.style.setProperty("--control-alpha", controlAlpha.toFixed(2));
  els.opacityRange.value = String(percent);
  els.opacityValue.textContent = `${percent}%`;
  return percent;
}

function loadWidgetOpacity() {
  let saved;
  try { saved = window.localStorage.getItem(OPACITY_KEY); } catch { /* Use the platform default. */ }
  applyWidgetOpacity(saved ?? els.opacityRange.value);
}

export function setSettingsOpen(open) {
  els.settingsPanel.hidden = !open;
  els.settingsBtn.setAttribute("aria-expanded", String(open));
}

function applyPinState(pinned) {
  document.body.classList.toggle("pinned", pinned);
  if (pinned) {
    resizeDrag = null;
    if (resizeFrame) window.cancelAnimationFrame(resizeFrame);
    resizeFrame = null;
    document.body.classList.remove("resizing");
    setDockHint(null);
  }
  els.pinBtn.classList.toggle("active", pinned);
  els.pinBtn.setAttribute("aria-pressed", String(pinned));
  const label = pinned ? t("取消钉住：恢复拖动") : t("钉住：置顶并锁定位置");
  els.pinBtn.title = label;
  els.pinBtn.setAttribute("aria-label", label);
}

async function loadPinState() {
  try {
    const result = await api.getWidgetTopmost?.();
    applyPinState(result?.pinned === true);
  } catch {
    applyPinState(false);
  }
}

let restarting = false;

export function syncRestartButton() {
  const { gravity, gravityDesktop } = widgetState;
  els.restartBtn.disabled = restarting || (gravity && (!gravityDesktop?.installed || gravityDesktop.statusUnknown));
  els.restartBtn.textContent = restartArmed ? t("确认重启") : !gravity ? t("重启 Codex")
    : gravityDesktop?.running ? t("重启 Antigravity") : t("打开 Antigravity");
}

export function resetRestartConfirm() {
  restartArmed = false;
  window.clearTimeout(restartConfirmTimer);
  restartConfirmTimer = null;
  els.restartBtn.classList.remove("confirming");
  syncRestartButton();
}

function flushResize() {
  resizeFrame = null;
  if (!resizeDrag) return;
  api.updateWidgetResize?.().catch(() => {});
}

function queueResize() {
  if (!resizeFrame) resizeFrame = window.requestAnimationFrame(flushResize);
}

function wireResizeHandles() {
  els.resizeHandles.forEach((handle) => {
    handle.addEventListener("pointerdown", (event) => {
      if (event.button !== 0 || document.body.classList.contains("pinned")) return;
      event.preventDefault();
      handle.setPointerCapture(event.pointerId);
      resizeDrag = {
        edge: handle.dataset.resizeEdge,
        pointerId: event.pointerId,
      };
      api.startWidgetResize?.(resizeDrag.edge).catch(() => {});
      document.body.classList.add("resizing");
    });
  });

  window.addEventListener("pointermove", (event) => {
    if (!resizeDrag || event.pointerId !== resizeDrag.pointerId) return;
    event.preventDefault();
    queueResize();
  });

  function finishResize(event) {
    if (!resizeDrag || event.pointerId !== resizeDrag.pointerId) return;
    if (resizeFrame !== null) {
      window.cancelAnimationFrame(resizeFrame);
      flushResize();
    }
    api.endWidgetResize?.().catch(() => {});
    resizeDrag = null;
    document.body.classList.remove("resizing");
  }
  window.addEventListener("pointerup", finishResize);
  window.addEventListener("pointercancel", finishResize);
  window.addEventListener("lostpointercapture", finishResize);
}

export function wireControls(refreshGravity) {
  syncRestartButton();
  els.pinBtn.addEventListener("click", async (event) => {
    event.stopPropagation();
    if (els.pinBtn.disabled) return;
    const nextPinned = els.pinBtn.getAttribute("aria-pressed") !== "true";
    els.pinBtn.disabled = true;
    applyPinState(nextPinned);
    try {
      const result = await api.setWidgetTopmost?.(nextPinned);
      applyPinState(result?.pinned === true);
      showToast(result?.pinned ? t("浮窗已钉住，位置已锁定") : t("浮窗已取消钉住，可拖动"));
    } catch (error) {
      applyPinState(!nextPinned);
      showToast(error instanceof Error ? error.message : String(error));
    } finally {
      els.pinBtn.disabled = false;
    }
  });
  els.settingsBtn.addEventListener("click", (event) => {
    event.stopPropagation();
    setSettingsOpen(els.settingsPanel.hidden);
  });
  els.settingsPanel.addEventListener("click", (event) => event.stopPropagation());
  els.opacityRange.addEventListener("input", () => {
    const percent = applyWidgetOpacity(els.opacityRange.value);
    try { window.localStorage.setItem(OPACITY_KEY, String(percent)); } catch { /* Keep this session usable. */ }
  });
  window.addEventListener("click", () => setSettingsOpen(false));
  if (!isMacPanel) {
    document.documentElement.addEventListener("mouseenter", () => api.widgetPointerEnter?.().catch(() => {}));
    document.documentElement.addEventListener("mouseleave", () => api.widgetPointerLeave?.().catch(() => {}));
  }
  els.restartBtn.addEventListener("click", async () => {
    const gravity = widgetState.gravity;
    const open = gravity && !widgetState.gravityDesktop?.running;
    if (!open && !restartArmed) {
      restartArmed = true;
      els.restartBtn.textContent = t("确认重启");
      els.restartBtn.classList.add("confirming");
      window.clearTimeout(restartConfirmTimer);
      restartConfirmTimer = window.setTimeout(resetRestartConfirm, 5000);
      showToast(gravity ? t("再次点击确认重启 Antigravity") : t("再次点击确认重启 Codex"));
      return;
    }
    window.clearTimeout(restartConfirmTimer);
    restarting = true;
    resetRestartConfirm();
    try {
      if (open) await api.gravityOpen("primary");
      else if (gravity) await api.gravityRestart();
      else await api.restartCodex();
      if (gravity) window.setTimeout(refreshGravity, 1300);
      if (!open && gravity === widgetState.gravity) showToast(t("已发送重启命令"));
    } catch (error) {
      showToast(error.message);
    } finally {
      restarting = false;
      resetRestartConfirm();
    }
  });
  els.mainBtn.addEventListener("click", () =>
    api.showMainWindow(widgetState.gravity ? "gravity" : "codex"));
  els.hideBtn.addEventListener("click", () => api.hideWidget());
  els.dockCollapseBtn?.addEventListener("click", async (event) => {
    event.stopPropagation();
    try {
      const result = await api.collapseWidgetDock?.();
      if (!result?.ok) showToast(t("请先把浮窗贴近屏幕边缘"));
    } catch (error) {
      showToast(error instanceof Error ? error.message : String(error));
    }
  });
  if (!isMacPanel) api.onWidgetDockHint?.(setDockHint);
  if (!isMacPanel) wireResizeHandles();
  loadWidgetOpacity();
  if (!isMacPanel) loadPinState();
}
