// WebKit versions without HTML popovers still need anchors, focus return,
// outside dismissal and the same deferred account render on close.
const native = typeof HTMLElement.prototype.showPopover === "function"
  && typeof HTMLElement.prototype.hidePopover === "function"
  && CSS.supports("selector(:popover-open)");
const triggers = new WeakMap();
let fallback;

export function menuOpen(menu) {
  return native ? menu.matches(":popover-open") : fallback === menu;
}

export function closeMenu(menu) {
  if (!menuOpen(menu)) return;
  if (native) return menu.hidePopover();
  fallback = null;
  menu.hidden = true;
  const trigger = triggers.get(menu);
  trigger?.setAttribute("aria-expanded", "false");
  if (menu.contains(document.activeElement)) trigger?.focus({ preventScroll: true });
  menu.dispatchEvent(new Event("toggle"));
}

function place(menu) {
  const trigger = triggers.get(menu);
  if (!trigger?.isConnected) return closeMenu(menu);
  const rect = trigger.getBoundingClientRect();
  menu.style.left = Math.max(8, Math.min(rect.right - menu.offsetWidth, innerWidth - menu.offsetWidth - 8)) + "px";
  menu.style.top = Math.max(8, Math.min(rect.bottom + 6, innerHeight - menu.offsetHeight - 8)) + "px";
  menu.querySelector("button:not([hidden]):not(:disabled)")?.focus({ preventScroll: true });
}

export function wireMenus() {
  const popovers = new Set(document.querySelectorAll("[popover]"));
  for (const menu of popovers) {
    if (!native) {
      menu.removeAttribute("popover");
      menu.hidden = true;
    }
    if (menu.classList.contains("action-menu")) {
      menu.addEventListener("toggle", () => { if (menuOpen(menu)) place(menu); });
    }
  }
  document.addEventListener("click", event => {
    const trigger = event.target.closest("button[popovertarget]");
    const menu = trigger && document.getElementById(trigger.getAttribute("popovertarget"));
    if (!popovers.has(menu)) return;
    triggers.set(menu, trigger);
    if (native) return;
    const closing = fallback === menu;
    if (fallback) closeMenu(fallback);
    if (closing) return;
    fallback = menu;
    menu.hidden = false;
    trigger.setAttribute("aria-expanded", "true");
    menu.dispatchEvent(new Event("toggle"));
  });
  if (native) return;
  document.addEventListener("pointerdown", event => {
    if (fallback && !fallback.contains(event.target) && !triggers.get(fallback)?.contains(event.target)) closeMenu(fallback);
  }, true);
  document.addEventListener("keydown", event => {
    if (fallback && event.key === "Escape") {
      event.preventDefault();
      closeMenu(fallback);
    }
  });
  window.addEventListener("blur", () => { if (fallback) closeMenu(fallback); });
}
