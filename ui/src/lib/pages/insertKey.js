// SPDX-License-Identifier: MPL-2.0

// Put issue keys into the Markdown of a page, after words someone selected in
// the page as it reads.
import { findIssueKeys } from '../references.js';
import { renderMarkdown } from '../markdown.js';

const wordsOf = (text) => [...text.matchAll(/[\p{L}\p{N}]+/gu)].map((m) => ({ word: m[0], start: m.index, end: m.index + m[0].length }));
/** Where `words` stand in a row in `all`: the index of the last one, each time. */
function placesOf(all, words) {
  const found = [];
  for (let i = words.length - 1; i < all.length; i++) if (words.every((w, j) => all[i - words.length + 1 + j].word === w)) found.push(i);
  return found;
}
/** Words that tell a place from others like it. */
const ENOUGH = 12;

/** Where in `body` the text ends that ends at `end` of `text`; -1 if that can't be told. */
function findPlace(body, { text, end }) {
  const read = wordsOf(text);
  const source = wordsOf(body);
  const last = read.findLastIndex((w) => w.start < end);
  // Words of a link, which only the source has, may stand between them: then fewer have to do.
  for (let n = Math.min(ENOUGH, last + 1); n > 0; n--) {
    const words = read.slice(last - n + 1, last + 1).map((w) => w.word);
    const inText = placesOf(read, words);
    const inBody = placesOf(source, words);
    if (inBody.length !== inText.length) continue;
    let at = source[inBody[inText.indexOf(last)]].end;
    // After what closes bold text, a link or the selected sentence.
    const closing = [...(/^[^\p{L}\p{N}\s\0]*/u.exec(text.slice(read[last].end, Math.max(end, read[last].end)))?.[0] ?? '')];
    for (;;) {
      const rest = body.slice(at);
      const markup = /^(?:\]\((?:<[^>\n]*>|[^()\s]*)\)|\]\[[^\]\n]*\]|[*_~`]+)/.exec(rest)?.[0];
      if (markup) at += markup.length;
      else if (closing.length && rest.startsWith(closing[0])) at += closing.shift().length;
      else return at;
    }
  }
  return -1;
}

function read(body) {
  const box = document.createElement('template');
  box.innerHTML = renderMarkdown(body);
  return box.content;
}
/** Whether the page reads as before, but for `keys`, which show as chips. */
function addsOnly(keys, before, after) {
  const now = read(after);
  const walker = document.createTreeWalker(now, NodeFilter.SHOW_TEXT);
  const found = new Set();
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (!node.parentElement?.closest('a, code, pre, h1, h2, h3, h4, h5, h6')) for (const { key } of findIssueKeys(node.nodeValue)) found.add(key);
  }
  const plain = (text) => text.replace(/\s+/g, '');
  const was = plain(read(before).textContent);
  return keys.every((k) => found.has(k)) && plain(now.textContent).replace(plain(keys.join(' ')), '') === was;
}

/**
 * @param {string} body @param {{ text: string, end: number }} place of the page as it read @param {string[]} keys
 * @returns {{ body: string, there: boolean }} `there`: at the place, not at the end of the page
 */
export function insertKeys(body, place, keys) {
  const at = findPlace(body, place);
  if (at >= 0) {
    const next = `${body.slice(0, at)} ${keys.join(' ')}${/^[\p{L}\p{N}([]/u.test(body.slice(at)) ? ' ' : ''}${body.slice(at)}`;
    if (addsOnly(keys, body, next)) return { body: next, there: true };
  }
  return { body: `${body.trimEnd()}\n\n${keys.join(' ')}\n`, there: false };
}
