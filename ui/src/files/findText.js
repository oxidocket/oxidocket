// SPDX-License-Identifier: MPL-2.0

// Finding words in a document. Only the pages in view are in the browser's
// page, so its own search cannot see the others.

/** @typedef {{ text: string, starts: number[] }} PageText the text of a page, and where each of its pieces starts */
/** @typedef {{ page: number, from: number, to: number }} Hit `page` counts from 0; `from` and `to` are places in its text */

/** More than this nobody goes through one by one. */
export const MAX_HITS = 1000;

/** Join the pieces of a page's text. A line end is a space: words are searched for, not lines. */
export function joinText(items) {
  const starts = [];
  let text = '';
  for (const { str, hasEOL } of items) {
    starts.push(text.length);
    text += hasEOL ? `${str} ` : str;
  }
  return { text, starts };
}

/** Lower case, letter for letter, so that places stay true (`İ` would become two). */
const fold = (s) => {
  const lower = s.toLowerCase();
  return lower.length === s.length ? lower : [...s].map((c) => (c.toLowerCase().length === c.length ? c.toLowerCase() : c)).join('');
};

/** The words of a query, for `hitsIn`; null if there are none. */
export function readQuery(query) {
  const words = fold(query).split(/\s+/).filter(Boolean);
  return words.length ? new RegExp(words.map((w) => w.replace(/[\\^$.*+?()[\]{}|/]/g, '\\$&')).join('\\s+'), 'gu') : null;
}

/** Where a page has the words. @returns {Hit[]} */
export function hitsIn({ text }, words, page, most = MAX_HITS) {
  const hits = [];
  for (const m of fold(text).matchAll(words)) {
    if (hits.length === most) break;
    hits.push({ page, from: m.index, to: m.index + m[0].length });
  }
  return hits;
}

/** The pieces of a page that a hit covers: `{ piece, from, to }`, places within the piece. */
export function piecesOf({ starts }, lengths, { from, to }) {
  const out = [];
  let piece = starts.findLastIndex((s) => s <= from);
  for (; piece < starts.length && starts[piece] < to; piece++) {
    const a = Math.max(0, from - starts[piece]);
    const b = Math.min(lengths[piece], to - starts[piece]);
    if (a < b) out.push({ piece, from: a, to: b });
  }
  return out;
}
