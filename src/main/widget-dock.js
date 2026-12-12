const { screen } = require("electron");
const geometry = require("./widget-geometry");
const views = require("./views");

const { createDockGeometry, WIDGET_DOCK_VISIBLE_SIZE } = require("./dock-geometry");
const WIDGET_DOCK_SETTLE_MS = 180;
const WIDGET_DOCK_COLLAPSE_MS = 420;
const WIDGET_DOCK_SUPPRESS_MOVE_MS = 280;
const WIDGET_DOCK_POLL_MS = 90;
const WIDGET_DOCK_COLLAPSE_VERIFY_MS = 260;
const WIDGET_DOCK_COLLAPSE_RETRY_MS = 360;
const WIDGET_DOCK_COLLAPSE_RETRY_LIMIT = 8;

function createWidgetDock({ isPinned, isResizing, widgetMaxHeightForBounds }) {
  const { isWidgetDockEdge, widgetDockEdgeForBounds, expandedWidgetBoundsForDock,
    collapsedWidgetBoundsForDock, boundsNear, pointOnCollapsedDockStrip } = createDockGeometry(widgetMaxHeightForBounds);
  const initialState = {
    edge: null,
    expandedBounds: null,
    collapsed: false,
    edgeHoverArmed: true,
    hintEdge: null,
    pointerInside: false,
    settleTimer: null,
    collapseTimer: null,
    verifyTimer: null,
    pollTimer: null,
    collapseRetryCount: 0,
    suppressMoveUntil: 0,
  };

  const widgetDockState = { ...initialState };

  function currentWidgetBoundsForPersistence() {
    if (!views.widgetWindow || views.widgetWindow.isDestroyed()) return null;
    if (widgetDockState.collapsed && widgetDockState.expandedBounds) return widgetDockState.expandedBounds;
    return views.widgetWindow.getBounds();
  }

  function applyBounds(bounds, nextBounds) {
    if (widgetDockState.edge && widgetDockState.collapsed) {
      widgetDockState.expandedBounds = expandedWidgetBoundsForDock(nextBounds, widgetDockState.edge);
      setWidgetDockBounds(
        collapsedWidgetBoundsForDock(widgetDockState.expandedBounds, widgetDockState.edge)
      );
    } else {
      if (widgetDockState.edge) {
        widgetDockState.expandedBounds = nextBounds;
        updateWidgetDockHint(widgetDockEdgeForBounds(nextBounds));
      }
      if (!boundsNear(bounds, nextBounds)) views.widgetWindow.setBounds(nextBounds, false);
    }
  }

  function afterResize(bounds) {
    if (bounds && widgetDockState.edge) {
      const edge = widgetDockEdgeForBounds(bounds);
      if (edge) {
        widgetDockState.edge = edge;
        widgetDockState.expandedBounds = expandedWidgetBoundsForDock(bounds, edge);
      } else {
        resetWidgetDockState();
      }
    }
  }

  function clearWidgetDockTimers() {
    if (widgetDockState.settleTimer) {
      clearTimeout(widgetDockState.settleTimer);
      widgetDockState.settleTimer = null;
    }
    if (widgetDockState.collapseTimer) {
      clearTimeout(widgetDockState.collapseTimer);
      widgetDockState.collapseTimer = null;
    }
    if (widgetDockState.verifyTimer) {
      clearTimeout(widgetDockState.verifyTimer);
      widgetDockState.verifyTimer = null;
    }
    if (widgetDockState.pollTimer) {
      clearInterval(widgetDockState.pollTimer);
      widgetDockState.pollTimer = null;
    }
  }

  function resetWidgetDockState({ keepPointer = true } = {}) {
    clearWidgetDockTimers();
    setWidgetDockSizing(false);
    Object.assign(widgetDockState, initialState, {
      pointerInside: keepPointer && widgetDockState.pointerInside,
    });
    sendWidgetDockHint(null);
  }

  function setWidgetDockBounds(bounds) {
    if (!views.widgetWindow || views.widgetWindow.isDestroyed()) return;
    widgetDockState.suppressMoveUntil = Date.now() + WIDGET_DOCK_SUPPRESS_MOVE_MS;
    views.widgetWindow.setBounds(bounds, false);
  }

  function sendWidgetDockHint(edge) {
    if (!views.widgetWindow || views.widgetWindow.isDestroyed()) return;
    const normalizedEdge = isWidgetDockEdge(edge) ? edge : null;
    widgetDockState.hintEdge = normalizedEdge;
    views.widgetWindow.webContents.send("widget:dock-hint", {
      available: Boolean(normalizedEdge && !widgetDockState.collapsed),
      edge: normalizedEdge,
    });
  }

  function updateWidgetDockHint(edge) {
    sendWidgetDockHint(edge || null);
  }

  function setWidgetDockSizing(collapsed) {
    if (!views.widgetWindow || views.widgetWindow.isDestroyed()) return;
    if (collapsed) {
      views.widgetWindow.setMinimumSize(WIDGET_DOCK_VISIBLE_SIZE, WIDGET_DOCK_VISIBLE_SIZE);
      return;
    }
    views.widgetWindow.setMinimumSize(geometry.WIDGET_MIN_WIDTH, geometry.WIDGET_MIN_HEIGHT);
  }

  function expandWidgetDock() {
    if (!isWidgetDockEdge(widgetDockState.edge) || !widgetDockState.expandedBounds) return;
    clearTimeout(widgetDockState.collapseTimer);
    widgetDockState.collapseTimer = null;
    if (widgetDockState.verifyTimer) {
      clearTimeout(widgetDockState.verifyTimer);
      widgetDockState.verifyTimer = null;
    }
    widgetDockState.collapsed = false;
    widgetDockState.edgeHoverArmed = true;
    widgetDockState.collapseRetryCount = 0;
    if (widgetDockState.pollTimer) {
      clearInterval(widgetDockState.pollTimer);
      widgetDockState.pollTimer = null;
    }
    setWidgetDockSizing(false);
    setWidgetDockBounds(widgetDockState.expandedBounds);
    updateWidgetDockHint(widgetDockState.edge);
  }

  function collapseWidgetDock({ force = false } = {}) {
    if (isPinned()) return;
    if (!views.widgetWindow || views.widgetWindow.isDestroyed()) return;
    if (!isWidgetDockEdge(widgetDockState.edge) || !widgetDockState.expandedBounds) return;
    if (widgetDockState.pointerInside && !force) return;
    const cursor = screen.getCursorScreenPoint();
    widgetDockState.edgeHoverArmed = !pointOnCollapsedDockStrip(cursor, widgetDockState.expandedBounds, widgetDockState.edge);
    widgetDockState.collapsed = true;
    updateWidgetDockHint(null);
    setWidgetDockSizing(true);
    setWidgetDockBounds(collapsedWidgetBoundsForDock(widgetDockState.expandedBounds, widgetDockState.edge));
    startWidgetDockPointerPoll();
    scheduleWidgetDockCollapseVerify();
  }

  function scheduleWidgetDockCollapse({ force = false, delay = WIDGET_DOCK_COLLAPSE_MS } = {}) {
    if (!isWidgetDockEdge(widgetDockState.edge) || widgetDockState.collapsed) return;
    if (widgetDockState.collapseTimer) clearTimeout(widgetDockState.collapseTimer);
    widgetDockState.collapseTimer = setTimeout(() => {
      widgetDockState.collapseTimer = null;
      collapseWidgetDock({ force });
    }, delay);
  }

  function scheduleWidgetDockCollapseVerify() {
    if (!isWidgetDockEdge(widgetDockState.edge) || !widgetDockState.expandedBounds) return;
    if (widgetDockState.verifyTimer) clearTimeout(widgetDockState.verifyTimer);
    widgetDockState.verifyTimer = setTimeout(() => {
      widgetDockState.verifyTimer = null;
      verifyWidgetDockCollapsed();
    }, WIDGET_DOCK_COLLAPSE_VERIFY_MS);
  }

  function verifyWidgetDockCollapsed() {
    if (!views.widgetWindow || views.widgetWindow.isDestroyed()) return;
    if (!isWidgetDockEdge(widgetDockState.edge) || !widgetDockState.expandedBounds || !widgetDockState.collapsed) return;

    const actualBounds = views.widgetWindow.getBounds();
    const targetBounds = collapsedWidgetBoundsForDock(widgetDockState.expandedBounds, widgetDockState.edge);
    if (boundsNear(actualBounds, targetBounds)) {
      widgetDockState.collapseRetryCount = 0;
      return;
    }

    if (widgetDockState.collapseRetryCount >= WIDGET_DOCK_COLLAPSE_RETRY_LIMIT) return;
    widgetDockState.collapseRetryCount += 1;

    const edge = widgetDockEdgeForBounds(actualBounds) || widgetDockState.edge;
    widgetDockState.edge = edge;
    widgetDockState.expandedBounds = expandedWidgetBoundsForDock(actualBounds, edge);
    widgetDockState.collapsed = false;
    setWidgetDockSizing(false);
    scheduleWidgetDockCollapse({ force: true, delay: WIDGET_DOCK_COLLAPSE_RETRY_MS });
  }

  function markWidgetNearDockEdge(edge, bounds) {
    if (!isWidgetDockEdge(edge) || !views.widgetWindow || views.widgetWindow.isDestroyed()) return;
    widgetDockState.edge = edge;
    widgetDockState.expandedBounds = bounds;
    widgetDockState.collapsed = false;
    widgetDockState.edgeHoverArmed = true;
    widgetDockState.collapseRetryCount = 0;
    setWidgetDockSizing(false);
    updateWidgetDockHint(edge);
  }

  function collapseWidgetToDock() {
    if (isPinned()) return { ok: false, reason: "pinned" };
    if (!views.widgetWindow || views.widgetWindow.isDestroyed()) return { ok: false };
    if (widgetDockState.collapsed) return { ok: true, collapsed: true };

    const bounds = views.widgetWindow.getBounds();
    const edge = widgetDockEdgeForBounds(bounds);
    if (!edge) return { ok: false, reason: "not-near-edge" };

    widgetDockState.edge = edge;
    widgetDockState.expandedBounds = expandedWidgetBoundsForDock(bounds, edge);
    widgetDockState.collapsed = false;
    widgetDockState.edgeHoverArmed = false;
    widgetDockState.collapseRetryCount = 0;
    collapseWidgetDock({ force: true });
    return { ok: true, edge };
  }

  function startWidgetDockPointerPoll() {
    if (widgetDockState.pollTimer || !widgetDockState.edge || !widgetDockState.expandedBounds) return;
    widgetDockState.pollTimer = setInterval(() => {
      if (!views.widgetWindow || views.widgetWindow.isDestroyed() || !views.widgetWindow.isVisible()) {
        resetWidgetDockState({ keepPointer: false });
        return;
      }
      if (!widgetDockState.edge || !widgetDockState.expandedBounds || isResizing()) return;

      const cursor = screen.getCursorScreenPoint();
      const stripActive = pointOnCollapsedDockStrip(cursor, widgetDockState.expandedBounds, widgetDockState.edge);

      if (widgetDockState.collapsed) {
        if (!stripActive) {
          widgetDockState.edgeHoverArmed = true;
          return;
        }
        if (widgetDockState.edgeHoverArmed) {
          expandWidgetDock();
        }
        return;
      }
    }, WIDGET_DOCK_POLL_MS);
  }

  function scheduleWidgetDockCheck() {
    if (isPinned()) return;
    if (!views.widgetWindow || views.widgetWindow.isDestroyed()) return;
    if (isResizing()) return;
    if (widgetDockState.settleTimer) clearTimeout(widgetDockState.settleTimer);
    const runDockCheck = () => {
      widgetDockState.settleTimer = null;
      if (isPinned()) return;
      if (!views.widgetWindow || views.widgetWindow.isDestroyed() || !views.widgetWindow.isVisible()) return;
      if (isResizing()) return;
      const waitMs = widgetDockState.suppressMoveUntil - Date.now();
      if (waitMs > 0) {
        widgetDockState.settleTimer = setTimeout(runDockCheck, waitMs + WIDGET_DOCK_SETTLE_MS);
        return;
      }

      const bounds = views.widgetWindow.getBounds();
      const edge = widgetDockEdgeForBounds(bounds);
      if (!edge) {
        if (widgetDockState.edge && !widgetDockState.collapsed) resetWidgetDockState();
        else if (!widgetDockState.collapsed) updateWidgetDockHint(null);
        return;
      }

      if (!widgetDockState.edge || widgetDockState.edge !== edge) {
        markWidgetNearDockEdge(edge, bounds);
        return;
      }

      if (!widgetDockState.collapsed) {
        widgetDockState.expandedBounds = bounds;
        updateWidgetDockHint(edge);
      }
    };
    widgetDockState.settleTimer = setTimeout(runDockCheck, WIDGET_DOCK_SETTLE_MS);
  }

  function handleWidgetPointerEnter() {
    widgetDockState.pointerInside = true;
    if (widgetDockState.edge && widgetDockState.collapsed && widgetDockState.edgeHoverArmed) {
      const cursor = screen.getCursorScreenPoint();
      if (pointOnCollapsedDockStrip(cursor, widgetDockState.expandedBounds, widgetDockState.edge)) expandWidgetDock();
    }
    return { ok: true };
  }

  function handleWidgetPointerLeave() {
    widgetDockState.pointerInside = false;
    return { ok: true };
  }

  return {
    currentWidgetBoundsForPersistence,
    applyBounds,
    afterResize,
    clearWidgetDockTimers,
    resetForPin() {
      if (widgetDockState.collapsed) expandWidgetDock();
      resetWidgetDockState();
    },
    expandWidgetDock,
    scheduleWidgetDockCheck,
    collapseWidgetToDock,
    handleWidgetPointerEnter,
    handleWidgetPointerLeave,
  };
}

module.exports = { createWidgetDock };
