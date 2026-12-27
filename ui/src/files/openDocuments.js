// SPDX-License-Identifier: MPL-2.0

/**
 * How many documents are open at once: each has two workers, fonts, pictures
 * and drawn pages. The ones nobody sees make room for the others.
 * @param {() => number} most
 */
export function createPlaces(most) {
  /** @type {Set<{ seen: () => boolean, leave: () => void }>} The longest open first. */
  const taken = new Set();
  return {
    /**
     * @param {{ seen: () => boolean, leave: () => void }} holder `leave`: it has to close, and has lost its place
     * @param {boolean} [asked] by the reader: then one that is seen makes room, too
     * @returns {boolean} whether it may open
     */
    take(holder, asked = false) {
      if (taken.has(holder)) return true;
      if (taken.size >= most()) {
        const other = [...taken].find((h) => !h.seen()) ?? (asked ? [...taken][0] : null);
        if (!other) return false;
        taken.delete(other);
        other.leave();
      }
      taken.add(holder);
      return true;
    },
    give: (holder) => void taken.delete(holder),
  };
}

const MOST = { phone: 2, desktop: 4 };
export const places = createPlaces(() => MOST[globalThis.matchMedia?.('(pointer: coarse)').matches ? 'phone' : 'desktop']);
