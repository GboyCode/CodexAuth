const WIDGET_WIDTH = 340;
const WIDGET_MIN_WIDTH = 300;
const WIDGET_MAX_WIDTH = 620;

// Match the single-line quota footer; keep two complete account rows at minimum height.
const WIDGET_BASE_HEIGHT = 415;

const WIDGET_ACCOUNT_ROW_DELTA = 49;
const WIDGET_MIN_ACCOUNT_ROWS = 2;
const WIDGET_MIN_HEIGHT = WIDGET_BASE_HEIGHT + (WIDGET_MIN_ACCOUNT_ROWS - 1) * WIDGET_ACCOUNT_ROW_DELTA;
const VALID_RESIZE_EDGES = new Set(["n", "e", "s", "w", "ne", "se", "sw", "nw"]);

function widgetHeightForAccounts(accountCount) {
  const numericCount = Number(accountCount);
  const count = Number.isFinite(numericCount) ? Math.max(0, Math.floor(numericCount)) : 0;
  const visibleRows = Math.max(WIDGET_MIN_ACCOUNT_ROWS, count);
  return WIDGET_BASE_HEIGHT + (visibleRows - 1) * WIDGET_ACCOUNT_ROW_DELTA;
}

function normalizeWidgetBounds(bounds) {
  if (!bounds || typeof bounds !== "object") return null;
  const x = Math.round(Number(bounds.x));
  const y = Math.round(Number(bounds.y));
  const width = Math.round(Number(bounds.width));
  const height = Math.round(Number(bounds.height));
  if (![x, y, width, height].every(Number.isFinite)) return null;
  return {
    x,
    y,
    width: clamp(width, WIDGET_MIN_WIDTH, WIDGET_MAX_WIDTH),
    height: Math.max(WIDGET_MIN_HEIGHT, height),
  };
}

function clamp(value, min, max) {
  return Math.max(min, Math.min(max, value));
}

module.exports = {
  WIDGET_WIDTH,
  WIDGET_MIN_WIDTH,
  WIDGET_MAX_WIDTH,
  WIDGET_MIN_ACCOUNT_ROWS,
  WIDGET_MIN_HEIGHT,
  VALID_RESIZE_EDGES,
  widgetHeightForAccounts,
  normalizeWidgetBounds,
  clamp,
};
