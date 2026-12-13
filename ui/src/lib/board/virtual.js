// SPDX-License-Identifier: MPL-2.0

// Windowing for long board columns: cards have a fixed height per density,
// so the rows in view follow from the scroll position alone.

/** Columns longer than this are virtualized (fixed-height rows); shorter ones size cards naturally. */
export const VIRTUAL_AFTER = 50;
export const useVirtual = (count) => count > VIRTUAL_AFTER;

/** The drop slot in a naturally sized list: before the first card whose middle is below `y`. */
export function slotFromCenters(centers, y) {
  const i = centers.findIndex((c) => c > y);
  return i < 0 ? centers.length : i;
}

/**
 * The drop slot under a pointer in a list of fixed-height rows (`count`
 * rows besides the moving cards). The open slot takes a row, and rows after
 * it shift down by one, so the slot under the pointer stays put.
 */
export function slotAt({ y, top, scrollTop, rowHeight, count }) {
  return Math.max(0, Math.min(count, Math.floor((y - top + scrollTop) / rowHeight)));
}

/**
 * @param {{ scrollTop: number, viewport: number, rowHeight: number, count: number,
 *           overscan?: number, pinned?: number[] }} p
 *   `pinned`: rows that must stay mounted (focus, drag source) wherever they are.
 * @returns {{ indices: number[], height: number }}
 */
export function visibleRows({ scrollTop, viewport, rowHeight, count, overscan = 4, pinned = [] }) {
  const height = count * rowHeight;
  if (!count) return { indices: [], height };
  // Before the first measurement, render a screenful rather than nothing.
  const view = viewport > 0 ? viewport : 12 * rowHeight;
  const first = Math.max(0, Math.floor(scrollTop / rowHeight) - overscan);
  const last = Math.min(count - 1, Math.ceil((scrollTop + view) / rowHeight) - 1 + overscan);
  const set = new Set();
  for (let i = first; i <= last; i++) set.add(i);
  for (const p of pinned) if (p >= 0 && p < count) set.add(p);
  return { indices: [...set].sort((a, b) => a - b), height };
}
