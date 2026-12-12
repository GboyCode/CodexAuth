import { api, t } from "../shared/ui.mjs";
import { els, showToast } from "./context.mjs";
import { destroyAccountPopover } from "./popover.mjs";

let accountOrderDrag = null;
export let suppressAccountClickUntil = 0;

let queued = false;
let force = false;

export function deferWhileDragging(manual) {
  if (!accountOrderDrag) return false;
  queued = true;
  force ||= manual;
  return true;
}

function accountRowIds() {
  return Array.from(els.accountList.querySelectorAll(".account-row"), (row) => row.dataset.accountId);
}

function clearAccountOrderDrag() {
  accountOrderDrag?.row?.classList.remove("dragging");
  els.accountList.classList.remove("reordering");
  accountOrderDrag = null;
  suppressAccountClickUntil = Date.now() + 250;
}

function moveDraggedAccountRow(pointerY) {
  if (!accountOrderDrag) return;
  const otherRows = Array.from(els.accountList.querySelectorAll(".account-row:not(.dragging)"));
  const nextRow = otherRows.find((row) => {
    const bounds = row.getBoundingClientRect();
    return pointerY < bounds.top + bounds.height / 2;
  });
  if (accountOrderDrag.row.nextElementSibling !== (nextRow ?? null)) {
    els.accountList.insertBefore(accountOrderDrag.row, nextRow ?? null);
  }

  const listBounds = els.accountList.getBoundingClientRect();
  const edgeSize = 24;
  if (pointerY < listBounds.top + edgeSize) els.accountList.scrollTop -= 12;
  if (pointerY > listBounds.bottom - edgeSize) els.accountList.scrollTop += 12;
}

export function wireReorder(refresh) {
  function finishDrag(changed = false) {
    clearAccountOrderDrag();
    const manual = force;
    const needsRefresh = changed || queued;
    queued = false;
    force = false;
    if (needsRefresh) refresh(!manual);
  }

  async function saveDraggedAccountOrder() {
    if (!accountOrderDrag || accountOrderDrag.saving) return;
    const { originalIds } = accountOrderDrag;
    const ids = accountRowIds();
    if (ids.every((id, index) => id === originalIds[index])) return finishDrag();
    accountOrderDrag.saving = true;
    try {
      await api.reorderAccounts(ids);
      showToast(t("账号顺序已保存"));
    } catch (error) {
      showToast(error.message);
    } finally {
      finishDrag(true);
    }
  }

  els.accountList.addEventListener("dragstart", event => {
    const row = event.target.closest(".account-row");
    if (!row || accountOrderDrag || !event.target.closest(".account-drag-handle") || !event.dataTransfer) {
      event.preventDefault();
      return;
    }
    destroyAccountPopover();
    accountOrderDrag = { row, originalIds: accountRowIds() };
    row.classList.add("dragging");
    els.accountList.classList.add("reordering");
    event.dataTransfer.effectAllowed = "move";
    event.dataTransfer.setData("text/plain", row.dataset.accountId);
    event.dataTransfer.setDragImage(row, 12, row.offsetHeight / 2);
  });
  els.accountList.addEventListener("dragend", () => {
    if (!accountOrderDrag || accountOrderDrag.saving) return;
    const originalOrder = new Map(accountOrderDrag.originalIds.map((accountId, index) => [accountId, index]));
    const rows = Array.from(els.accountList.querySelectorAll(".account-row"));
    rows
      .sort((left, right) => originalOrder.get(left.dataset.accountId) - originalOrder.get(right.dataset.accountId))
      .forEach((accountRow) => els.accountList.append(accountRow));
    finishDrag();
  });
  els.accountList.addEventListener("dragover", (event) => {
    if (!accountOrderDrag || accountOrderDrag.saving) return;
    event.preventDefault();
    if (event.dataTransfer) event.dataTransfer.dropEffect = "move";
    moveDraggedAccountRow(event.clientY);
  });
  els.accountList.addEventListener("drop", (event) => {
    if (!accountOrderDrag || accountOrderDrag.saving) return;
    event.preventDefault();
    saveDraggedAccountOrder();
  });
}
