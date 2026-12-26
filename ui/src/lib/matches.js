// SPDX-License-Identifier: MPL-2.0

// Where the words of a search are in what the server found for them.
import { highlight } from './fuzzy.js';
import { plainText } from './markdownText.js';
import { stripBidi } from './text.js';

/** Characters of a snippet to keep before its match. */
const BEFORE = 24;
/** What starts a block of Markdown: a heading, a list item, a quote. */
const BLOCK_MARK = /^[\t ]*(?:#{1,6}|[-*+]|\d{1,9}[.)]|>)[\t ]+/gm;

/**
 * Every character that belongs to a match, for `highlight`.
 * @param {string} text @param {string} query as typed
 * @param {{ starts?: boolean }} [opts] `starts`: only at the beginnings of words
 */
export function matchIndices(text, query, { starts = false } = {}) {
  // Letters and digits only, so nothing in them means anything to the pattern.
  const words = [...new Set(query.match(/[\p{L}\p{N}\p{M}]+/gu))].sort((a, b) => b.length - a.length);
  if (!words.length) return [];
  const found = text.matchAll(new RegExp(`${starts ? '(?<![\\p{L}\\p{N}])' : ''}(?:${words.join('|')})`, 'giu'));
  return [...found].flatMap((m) => Array.from({ length: m[0].length }, (_, i) => m.index + i));
}

/**
 * A piece of a page's Markdown as plain words, beginning shortly before its match.
 * @param {string|null|undefined} markdown @param {string} query
 * @returns {{ text: string, match: boolean }[]}
 */
export function snippetParts(markdown, query) {
  let text = stripBidi(plainText((markdown ?? '').replace(BLOCK_MARK, '')));
  const first = matchIndices(text, query, { starts: true })[0] ?? 0;
  if (first > BEFORE) {
    const space = text.indexOf(' ', first - BEFORE);
    if (space >= 0 && space < first) text = `…${text.slice(space + 1)}`;
  }
  return highlight(text, matchIndices(text, query, { starts: true }));
}
