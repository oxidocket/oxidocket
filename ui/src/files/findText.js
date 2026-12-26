// SPDX-License-Identifier: MPL-2.0

// Finding words in a document. Only the pages in view are in the browser's
// page, so its own search cannot see the others.

/** @typedef {{ text: string, starts: number[] }} PageText the text of a page, and where each of its pieces starts */
/** @typedef {{ page: number, from: number, to: number }} Hit `page` counts from 0; `from` and `to` are places in its text */

/** More than this nobody goes through one by one. */
export const MAX_HITS = 1000;

/** Join the pieces of a page's text, with a line feed at each line end. */
export function joinText(items) {
  const starts = [];
  let text = '';
  for (const { str, hasEOL } of items) {
    starts.push(text.length);
    text += hasEOL ? `${str}\n` : str;
  }
  return { text, starts };
}

// The same letter can be written in many ways, and PDFs use them all: with the
// accent apart, as a ligature, or as the radical that looks the same (Chrome
// on a Mac). Both sides are brought to one form (NFKC, lower case).

/** Simplified and Japanese radicals that Unicode itself does not equate with their letters. */
const RADICALS = new Map([...'⺠民⻁虎⻄西⻅见⻆角⻉贝⻋车⻑長⻓长⻔门⻘青⻙韦⻚页⻛风⻜飞⻝食⻢马⻣骨⻤鬼⻥鱼⻦鸟⻧卤⻨麦⻩黄⻪黾⻫斉⻬齐⻭歯⻮齿⻯竜⻰龙⻲亀'].reduce((pairs, c, i) => (i % 2 ? pairs.at(-1).push(c) : pairs.push([c]), pairs), []));
/** Stands for a hyphen at a line end: it may divide a word or belong to it. */
const DIVIDED = '\u0001';
const ASIAN = String.raw`[\p{scx=Han}\p{scx=Hira}\p{scx=Kana}]`;
/**
 * A hyphen that ends a line, a line end where no space belongs, or a letter
 * with all that belongs to it: its accents, or the parts of a Korean syllable.
 */
const LETTERS = new RegExp(
  [
    String.raw`(?<hyphen>(?<=\p{L}\p{M}*)[-\u2010\u00AD][^\S\n]*\n\s*(?=\p{L}))`,
    `(?<nothing>(?<=${ASIAN})\\n+(?=${ASIAN}))`,
    String.raw`[\u1100-\u115F]+[\u1160-\u11FF]*`,
    String.raw`[^][\p{M}\uFF9E\uFF9F]*`,
  ].join('|'),
  'gu',
);
const foldLetter = (s) =>
  (RADICALS.get(s) ?? s)
    .normalize('NFKC')
    .replace(/[\u00AD\u200B-\u200D\u2060\uFEFF]/g, '')
    .replace('\u2010', '-')
    .toLowerCase();

/** `text` in the form to compare, and where the letter behind each place in it begins and ends. */
function fold(text) {
  let folded = '';
  const begins = [];
  const ends = [];
  for (const m of text.matchAll(LETTERS)) {
    const letter = m.groups.hyphen ? DIVIDED : m.groups.nothing ? '' : foldLetter(m[0]);
    folded += letter;
    for (let i = 0; i < letter.length; i++) {
      begins.push(m.index);
      ends.push(m.index + m[0].length);
    }
  }
  return { folded, begins, ends };
}

const HYPHEN = `[-${DIVIDED}]`;
const wordPattern = (word) => [...word].map((c) => (c === '-' ? HYPHEN : c.replace(/[\\^$.*+?()[\]{}|/]/, '\\$&'))).join(`${DIVIDED}?`);

/** The words of a query, for `hitsIn`; null if there are none. */
export function readQuery(query) {
  const words = fold(query).folded.split(/\s+/).filter(Boolean);
  // A divided word is copied with a space after its hyphen.
  const between = (word) => (word.endsWith('-') ? '\\s*' : '\\s+');
  return words.length ? new RegExp(words.map((word, n) => wordPattern(word) + (n < words.length - 1 ? between(word) : '')).join(''), 'gu') : null;
}

/** Where a page has the words. @returns {Hit[]} */
export function hitsIn({ text }, words, page, most = MAX_HITS) {
  const { folded, begins, ends } = fold(text);
  const hits = [];
  for (const m of folded.matchAll(words)) {
    if (hits.length === most) break;
    hits.push({ page, from: begins[m.index], to: ends[m.index + m[0].length - 1] });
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
