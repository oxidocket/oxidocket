// SPDX-License-Identifier: MPL-2.0

// Label chips on a card show in one row; the ones that don't fit wrap out of
// sight and a "+N" chip says how many.

/** How many chips (by their offsetTop) wrapped below the first row. */
export const wrappedCount = (tops) => (tops.length ? tops.filter((t) => t > tops[0]).length : 0);

/**
 * Attachment for the chip row: calls `onCount(n)` with the number of hidden
 * chips whenever the row's size changes.
 * @param {(n: number) => void} onCount
 */
export function countWrapped(onCount) {
  /** @param {HTMLElement} node */
  return (node) => {
    const measure = () => onCount(wrappedCount([...node.querySelectorAll('[data-label]')].map((c) => /** @type {HTMLElement} */ (c).offsetTop)));
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(measure);
    ro.observe(node);
    return () => ro.disconnect();
  };
}
