// SPDX-License-Identifier: MPL-2.0

// Where the pages of a document stand in the viewer, and how large they are
// drawn. Lengths are CSS pixels, and a scale of 1 is the size on paper. The
// document is untrusted: a page may be 200 inches wide or a hair high.

/** @typedef {{ width: number, height: number }} Size */
/** @typedef {'width'|number} Zoom fit the width, or a scale */
/** @typedef {{ tops: number[], scales: number[], sizes: Size[], width: number, height: number }} Layout */

export const GAP = 12;
export const MIN_ZOOM = 0.25;
export const MAX_ZOOM = 4;
/** Text wider than this is hard to read, also when there is room. */
const MAX_FIT_WIDTH = 1100;
const MAX_FIT_HEIGHT = 20_000;
/** Browsers cut off what is higher or wider (Firefox at about 17.8 million). */
const MAX_LENGTH = 16_000_000;
/** The most pages drawn at once. */
export const MAX_DRAWN = 8;

const clamp = (n, low, high) => Math.min(Math.max(n, low), high);

/**
 * One page under the other. A page that is not loaded yet is taken to be as
 * large as the first one.
 * @param {Array<Size|undefined>} known by index; the first must be there
 * @param {number} count
 * @param {Zoom} zoom
 * @param {number} room the width there is
 * @returns {Layout}
 */
export function arrange(known, count, zoom, room) {
  const most = MAX_LENGTH / count - GAP;
  const layout = { tops: [], scales: [], sizes: [], width: 0, height: GAP };
  for (let i = 0; i < count; i++) {
    const { width, height } = known[i] ?? known[0];
    const wanted = zoom === 'width' ? Math.min(Math.min(room, MAX_FIT_WIDTH) / width, MAX_FIT_HEIGHT / height) : zoom;
    const scale = Math.min(wanted, most / height, MAX_LENGTH / width);
    const size = { width: width * scale, height: height * scale };
    layout.tops.push(layout.height);
    layout.scales.push(scale);
    layout.sizes.push(size);
    layout.width = Math.max(layout.width, size.width);
    layout.height += size.height + GAP;
  }
  return layout;
}

/** The index of the page at `y`, or of the one above a gap. */
export function pageAt({ tops }, y) {
  let low = 0;
  let high = tops.length - 1;
  while (low < high) {
    const middle = Math.ceil((low + high) / 2);
    if (tops[middle] <= y) low = middle;
    else high = middle - 1;
  }
  return low;
}

/**
 * The pages to draw while `top` to `bottom` is in view: those in view and one
 * on each side, but not more than `MAX_DRAWN`.
 * @returns {number[]} indexes in order
 */
export function pagesToDraw(layout, top, bottom) {
  const first = Math.max(0, pageAt(layout, top) - 1);
  const last = Math.min(layout.tops.length - 1, pageAt(layout, bottom) + 1);
  return Array.from({ length: Math.min(last - first + 1, MAX_DRAWN) }, (_, i) => first + i);
}

/** A place in the document that stays the same when pages change their size. */
export function placeAt(layout, y) {
  const index = pageAt(layout, y);
  return { index, part: (y - layout.tops[index]) / layout.sizes[index].height };
}
export const topOf = (layout, { index, part }) => layout.tops[index] + part * layout.sizes[index].height;

const STEPS = [MIN_ZOOM, 0.5, 0.75, 1, 1.25, 1.5, 2, 3, MAX_ZOOM];
/** The next step up (`1`) or down (`-1`) from a scale. */
export function zoomStep(scale, direction) {
  const next = direction > 0 ? STEPS.find((s) => s > scale * 1.01) : STEPS.findLast((s) => s < scale * 0.99);
  return next ?? clamp(scale, MIN_ZOOM, MAX_ZOOM);
}
export const zoomBy = (scale, factor) => clamp(scale * factor, MIN_ZOOM, MAX_ZOOM);

/** Canvases above this many pixels stay empty or end the tab, on phones much earlier than elsewhere. */
export const MAX_PIXELS = { phone: 2 ** 22, desktop: 2 ** 24 };
const MAX_SIDE = 8192;

/** The size of the canvas for a page, as sharp as the screen (`density`) unless that is too large. */
export function canvasSize({ width, height }, density, maxPixels) {
  const ratio = Math.min(density, Math.sqrt(maxPixels / (width * height)), MAX_SIDE / width, MAX_SIDE / height);
  return { ratio, width: Math.max(1, Math.floor(width * ratio)), height: Math.max(1, Math.floor(height * ratio)) };
}
