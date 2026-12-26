// SPDX-License-Identifier: MPL-2.0

// Where the words of a search are in what the server found for them.
import { highlight } from './fuzzy.js';
import { stripBidi } from './text.js';

/** Characters of a snippet to keep before its match. */
const BEFORE = 24;

/** Letters that are no plain one with an accent. The same as in `search/words.rs`. */
const PLAIN = { đ: 'd', ħ: 'h', ı: 'i', ŀ: 'l', ł: 'l', ŉ: 'n', ø: 'o', ŧ: 't' };
/** Scripts without spaces: a word can be found anywhere in them. */
const DENSE = '[\\p{Script=Han}\\p{Script=Hiragana}\\p{Script=Katakana}ー\\p{Script=Thai}\\p{Script=Lao}\\p{Script=Khmer}\\p{Script=Myanmar}\\p{Script=Tibetan}]';
const LETTER = '[\\p{L}\\p{N}\\p{M}]';
const WORDS = new RegExp(`${DENSE}+|(?:(?!${DENSE})${LETTER})+`, 'gu');
/** Where a new word begins without a space: `pageScope`. */
const JOINT = '\0';

/** Text as the server compares it (`fold` in `search/words.rs`), and where each of its characters was: `[from, to]`. */
function fold(text) {
  let folded = '';
  let before = '';
  const places = [];
  let from = 0;
  for (const c of text) {
    const to = from + c.length;
    const plain = c.normalize('NFD').toLowerCase().replace(/[\u0300-\u036f]/g, '').replace(/[đħıŀłŉøŧ]/g, (l) => PLAIN[l]);
    if (plain) {
      const all = /\p{Ll}/u.test(before) && /\p{Lu}/u.test(c) ? JOINT + plain : plain;
      folded += all;
      for (let i = 0; i < all.length; i++) places.push([from, to]);
      before = c;
    } else if (places.length) places[places.length - 1] = [places.at(-1)[0], to];
    from = to;
  }
  return { folded, places };
}

/**
 * Every character that belongs to a match, for `highlight`.
 * @param {string} text @param {string} query as typed
 * @param {{ starts?: boolean }} [opts] `starts`: only at the beginnings of words
 */
export function matchIndices(text, query, { starts = false } = {}) {
  // Letters and digits only, so nothing in them means anything to the pattern.
  const words = [...new Set(fold(query).folded.replaceAll(JOINT, '').match(WORDS))].sort((a, b) => b.length - a.length);
  if (!words.length) return [];
  const { folded, places } = fold(text);
  const start = starts ? `(?:(?<!${LETTER})|(?=${DENSE}))` : '';
  const found = folded.matchAll(new RegExp(`${start}(?:${words.map((w) => [...w].join(`${JOINT}?`)).join('|')})`, 'gu'));
  const all = new Set();
  for (const m of found) {
    for (const [from, to] of places.slice(m.index, m.index + m[0].length)) for (let i = from; i < to; i++) all.add(i);
  }
  return [...all];
}

/**
 * What the server found in a page, beginning shortly before its match. It is
 * plain text already: a `*` in it is one that a reader sees.
 * @param {string|null|undefined} found @param {string} query
 * @returns {{ text: string, match: boolean }[]}
 */
export function snippetParts(found, query) {
  let text = stripBidi(found ?? '');
  const first = matchIndices(text, query, { starts: true })[0] ?? 0;
  if (first > BEFORE) {
    const space = text.indexOf(' ', first - BEFORE);
    if (space >= 0 && space < first) text = `…${text.slice(space + 1)}`;
  }
  return highlight(text, matchIndices(text, query, { starts: true }));
}
