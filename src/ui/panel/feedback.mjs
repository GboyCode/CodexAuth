import { api, q, t } from "../shared/ui.mjs";
import { els } from "./context.mjs";
import { menuOpen } from "./menus.mjs";

export function wireFeedback() {
  const button = document.querySelector("#feedbackBtn");
  const panel = document.querySelector("#feedbackPopover");
  const qr = document.querySelector("#feedbackQr");
  const hint = document.querySelector("#feedbackHint");
  const loading = document.querySelector("#feedbackLoading");
  const error = document.querySelector("#feedbackError");
  const retry = document.querySelector("#feedbackRetry");
  let expiresAt = 0;
  let pending = false;

  async function loadQr() {
    if (pending || Date.now() < expiresAt) return;
    pending = true;
    qr.hidden = hint.hidden = error.hidden = true;
    loading.hidden = false;
    try {
      qr.src = await api.getFeedbackQr();
      await qr.decode();
      expiresAt = Date.now() + 5 * 60_000;
      qr.hidden = hint.hidden = false;
    } catch {
      qr.removeAttribute("src");
      error.hidden = false;
    } finally {
      loading.hidden = true;
      pending = false;
    }
  }

  panel.addEventListener("toggle", () => {
    const open = menuOpen(panel);
    button.setAttribute("aria-expanded", String(open));
    if (open) {
      qr.alt = t("微信交流群二维码");
      loadQr();
    }
  });
  retry.addEventListener("click", () => {
    button.focus({ preventScroll: true });
    loadQr();
  });
}

export function formatDate(value) {
  if (!value) return t("从未切换");
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return q.formatDateTime(date);
}

let toastTimer;
export function showToast(message) {
  message = t(message);
  window.clearTimeout(toastTimer);
  els.toast.classList.remove("show");
  document.querySelectorAll(".dialog-notice").forEach((notice) => { notice.hidden = true; });
  const dialog = document.querySelector("dialog[open]");
  if (dialog) {
    let notice = dialog.querySelector(".dialog-notice");
    if (!notice) {
      notice = document.createElement("p");
      notice.className = "inline-notice dialog-notice";
      notice.setAttribute("role", "status");
      (dialog.querySelector(".dialog-content") || dialog).append(notice);
    }
    notice.textContent = message;
    notice.hidden = false;
    toastTimer = window.setTimeout(() => { notice.hidden = true; }, 5000);
    return;
  }
  els.toast.textContent = message;
  els.toast.classList.add("show");
  toastTimer = window.setTimeout(() => {
    els.toast.classList.remove("show");
  }, 2600);
}

const refreshStateTimers = new WeakMap();

export function flashRefreshState(element, nextState) {
  if (!element || typeof element.setAttribute !== "function") return;
  const previousTimer = refreshStateTimers.get(element);
  if (previousTimer && typeof window.clearTimeout === "function") window.clearTimeout(previousTimer);
  if (!nextState) {
    element.removeAttribute?.("data-refresh-state");
    refreshStateTimers.delete(element);
    return;
  }
  element.setAttribute("data-refresh-state", nextState);
  if (typeof window.setTimeout === "function") {
    const timer = window.setTimeout(() => {
      element.removeAttribute?.("data-refresh-state");
      refreshStateTimers.delete(element);
    }, 2200);
    refreshStateTimers.set(element, timer);
  }
}

function setBusy(element, busy, text) {
  if (!element) return;
  if (busy) {
    flashRefreshState(element, null);
    element.dataset.previousText = element.textContent;
    element.textContent = text;
    element.disabled = true;
    element.setAttribute?.("aria-busy", "true");
    return;
  }
  element.textContent = element.dataset.previousText || element.textContent;
  delete element.dataset.previousText;
  element.disabled = false;
  element.removeAttribute?.("aria-busy");
}

export async function withAction(element, busyText, task) {
  try {
    setBusy(element, true, busyText);
    await task();
  } catch (error) {
    showToast(error instanceof Error ? error.message : String(error));
  } finally {
    setBusy(element, false);
  }
}
