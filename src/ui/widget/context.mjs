import { api, t } from "../shared/ui.mjs";

export const isMacPanel = api.platform === "darwin";
export const els = {
  currentIdentity: document.querySelector("#currentIdentity"),
  sessionWindowTitle: document.querySelector("#sessionWindowTitle"),
  sessionPercent: document.querySelector("#sessionPercent"),
  sessionMeter: document.querySelector("#sessionMeter"),
  sessionReset: document.querySelector("#sessionReset"),
  weeklyPercent: document.querySelector("#weeklyPercent"),
  weeklyMeter: document.querySelector("#weeklyMeter"),
  weeklyReset: document.querySelector("#weeklyReset"),
  quotaFreshness: document.querySelector("#quotaFreshness"),
  resetCreditsInfo: document.querySelector("#resetCreditsInfo"),
  accountList: document.querySelector("#accountList"),
  gravityList: document.querySelector("#gravityQuickList"),
  refreshBtn: document.querySelector("#refreshBtn"),
  restartBtn: document.querySelector("#restartBtn"),
  mainBtn: document.querySelector("#mainBtn"),
  pinBtn: document.querySelector("#pinBtn"),
  settingsBtn: document.querySelector("#settingsBtn"),
  settingsPanel: document.querySelector("#settingsPanel"),
  opacityRange: document.querySelector("#opacityRange"),
  opacityValue: document.querySelector("#opacityValue"),
  hideBtn: document.querySelector("#hideBtn"),
  dockCollapseBtn: document.querySelector("#dockCollapseBtn"),
  dockCollapseIcon: document.querySelector("#dockCollapseIcon"),
  toast: document.querySelector("#toast"),
  resizeHandles: document.querySelectorAll("[data-resize-edge]"),
};

let toastTimer;
export function showToast(message) {
  message = t(message);
  window.clearTimeout(toastTimer);
  els.toast.textContent = message;
  els.toast.classList.add("show");
  toastTimer = window.setTimeout(() => els.toast.classList.remove("show"), 2200);
}

export const widgetState = { snapshot: null, gravity: false, gravityDesktop: null, restartAfterSwitch: true };
