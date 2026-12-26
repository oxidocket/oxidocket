// SPDX-License-Identifier: MPL-2.0

// The paragraph someone is at, so that reading and editing the same text show
// the same part of it. Both render one element per Markdown block.

/** What stands above this line (px) is under the bars. */
const LINE = 120;

/** @typedef {{ index: number, of: number, y: number }} Place */

/** @param {Element|null|undefined} text the element whose children are the blocks @returns {Place|null} null at its beginning */
export function placeIn(text) {
  const tops = [...(text?.children ?? [])].map((b) => b.getBoundingClientRect().top);
  const index = tops.findLastIndex((y) => y <= LINE);
  return index < 0 ? null : { index, of: tops.length, y: tops[index] };
}

/** Bring that block to the same height on the screen. @param {Element|null|undefined} text @param {Place} place @returns {Element|null} it */
export function goToPlace(text, place) {
  const blocks = text?.children ?? [];
  if (!blocks.length) return null;
  // Not quite the same blocks: about as far down.
  const index = blocks.length === place.of ? place.index : Math.round((place.index / place.of) * blocks.length);
  const block = blocks[Math.min(index, blocks.length - 1)];
  const by = block.getBoundingClientRect().top - place.y;
  if (Math.abs(by) > 1) scrollBy({ top: by, behavior: 'instant' });
  return block;
}
