import { api } from "../shared/ui.mjs";
import { els, isMacPanel, widgetState } from "./context.mjs";

let accountListOverflowFrame = null;
function updateAccountListOverflow() {
  accountListOverflowFrame = null;
  const list = widgetState.gravity ? els.gravityList : els.accountList;
  list.classList.toggle("scrollable", list.scrollHeight > list.clientHeight + 1);
  fitMacPanelToContent();
}

let lastMacPanelHeight = 0;
function fitMacPanelToContent() {
  if (!isMacPanel || document.body.classList.contains("panel-closing")) return;
  const widget = document.querySelector(".widget");
  const accounts = document.querySelector(".accounts");
  const providers = document.getElementById("widgetProviders");
  const cliBanner = document.getElementById("gravityWidgetCliBanner");
  const list = widgetState.gravity ? els.gravityList : els.accountList;
  const vertical = (element, properties) => {
    const style = getComputedStyle(element);
    return properties.reduce((total, property) => total + (parseFloat(style[property]) || 0), 0);
  };
  const margins = ["marginTop", "marginBottom"];
  const edges = ["paddingTop", "paddingBottom", "borderTopWidth", "borderBottomWidth"];
  const outer = element => element && !element.hidden ? element.offsetHeight + vertical(element, margins) : 0;
  const listStyle = getComputedStyle(list);
  const count = Math.max(1, list.children.length);
  const rowHeight = parseFloat(listStyle.gridAutoRows) || 42;
  const rowsHeight = count * rowHeight + (count - 1) * (parseFloat(listStyle.rowGap) || 0);
  const height = Math.ceil(vertical(widget, edges)
    + outer(document.querySelector(".widget-head")) + outer(providers) + outer(cliBanner)
    + outer(document.querySelector(".quota-card")) + outer(document.querySelector(".quick-actions"))
    + vertical(accounts, [...margins, ...edges]) + outer(accounts.querySelector(".section-title"))
    + vertical(list, [...margins, ...edges]) + rowsHeight);
  if (!Number.isFinite(height) || height === lastMacPanelHeight) return;
  lastMacPanelHeight = height;
  api.fitMacPanel?.(height).catch(() => { lastMacPanelHeight = 0; });
}

export function queueAccountListOverflowUpdate() {
  if (accountListOverflowFrame !== null) return;
  accountListOverflowFrame = window.requestAnimationFrame(updateAccountListOverflow);
}

export function wirePanelFocus() {
  if (!isMacPanel) return;
  const panel = document.querySelector(".widget");
  panel.tabIndex = -1;
  let focusFrame = null;
  let interacted = false;

  // AppKit can send several activation events per opening. A late event or
  // animation frame must never undo the user's first Tab or pointer click.
  function stopAutoFocus() {
    interacted = true;
    if (focusFrame !== null) window.cancelAnimationFrame(focusFrame);
    focusFrame = null;
  }
  window.addEventListener("keydown", stopAutoFocus, true);
  window.addEventListener("pointerdown", stopAutoFocus, true);

  api.onMacPanelVisibility?.(({ visible }) => {
    document.body.classList.toggle("panel-closing", !visible);
    if (!visible) {
      stopAutoFocus();
      interacted = false;
      return;
    }
    queueAccountListOverflowUpdate();
    if (interacted || focusFrame !== null) return;
    panel.focus({ preventScroll: true });
    focusFrame = window.requestAnimationFrame(() => {
      focusFrame = null;
      panel.focus({ preventScroll: true });
    });
  });
}
