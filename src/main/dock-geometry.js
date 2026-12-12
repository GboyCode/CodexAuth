const { screen } = require("electron");
const geometry = require("./widget-geometry");
const WIDGET_DOCK_EDGE_THRESHOLD = 12;
const WIDGET_DOCK_VISIBLE_SIZE = 12;
const WIDGET_DOCK_STRIP_GRACE = 4;

function createDockGeometry(widgetMaxHeightForBounds) {
  function widgetWorkAreaForBounds(bounds) {
    return screen.getDisplayMatching(bounds).workArea;
  }

  function isWidgetDockEdge(edge) {
    return edge === "left" || edge === "right";
  }

  function widgetDockEdgeForBounds(bounds) {
    if (!bounds) return null;
    const workArea = widgetWorkAreaForBounds(bounds);
    const distances = [
      { edge: "left", value: Math.abs(bounds.x - workArea.x) },
      { edge: "right", value: Math.abs(workArea.x + workArea.width - (bounds.x + bounds.width)) },
    ].sort((a, b) => a.value - b.value);
    return distances[0]?.value <= WIDGET_DOCK_EDGE_THRESHOLD ? distances[0].edge : null;
  }

  function expandedWidgetBoundsForDock(bounds, edge) {
    const workArea = widgetWorkAreaForBounds(bounds);
    const width = geometry.clamp(bounds.width, geometry.WIDGET_MIN_WIDTH, geometry.WIDGET_MAX_WIDTH);
    const height = geometry.clamp(bounds.height, geometry.WIDGET_MIN_HEIGHT, widgetMaxHeightForBounds(bounds));
    let x = geometry.clamp(bounds.x, workArea.x, workArea.x + workArea.width - width);
    let y = geometry.clamp(bounds.y, workArea.y, workArea.y + workArea.height - height);

    if (edge === "left") x = workArea.x;
    if (edge === "right") x = workArea.x + workArea.width - width;

    return { x, y, width, height };
  }

  function collapsedWidgetBoundsForDock(expandedBounds, edge) {
    const workArea = widgetWorkAreaForBounds(expandedBounds);
    const bounds = { ...expandedBounds };
    if (edge === "left") bounds.x = workArea.x - bounds.width + WIDGET_DOCK_VISIBLE_SIZE;
    if (edge === "right") bounds.x = workArea.x + workArea.width - WIDGET_DOCK_VISIBLE_SIZE;
    return bounds;
  }

  function boundsNear(left, right, tolerance = 2) {
    return (
      left &&
      right &&
      Math.abs(left.x - right.x) <= tolerance &&
      Math.abs(left.y - right.y) <= tolerance &&
      Math.abs(left.width - right.width) <= tolerance &&
      Math.abs(left.height - right.height) <= tolerance
    );
  }

  function pointOnCollapsedDockStrip(point, expandedBounds, edge) {
    const workArea = widgetWorkAreaForBounds(expandedBounds);
    const padding = WIDGET_DOCK_STRIP_GRACE;
    if (edge === "left") {
      return (
        point.x <= workArea.x + WIDGET_DOCK_VISIBLE_SIZE + padding &&
        point.y >= expandedBounds.y - padding &&
        point.y <= expandedBounds.y + expandedBounds.height + padding
      );
    }
    if (edge === "right") {
      return (
        point.x >= workArea.x + workArea.width - WIDGET_DOCK_VISIBLE_SIZE - padding &&
        point.y >= expandedBounds.y - padding &&
        point.y <= expandedBounds.y + expandedBounds.height + padding
      );
    }
    return false;
  }

  return { isWidgetDockEdge, widgetDockEdgeForBounds, expandedWidgetBoundsForDock,
    collapsedWidgetBoundsForDock, boundsNear, pointOnCollapsedDockStrip };
}

module.exports = { createDockGeometry, WIDGET_DOCK_VISIBLE_SIZE };
