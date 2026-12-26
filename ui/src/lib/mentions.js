// SPDX-License-Identifier: MPL-2.0

// @mentions in Markdown. They are stored as plain text ("@ada") so the
// Markdown stays portable; the server notifies mentioned people who can see
// the project. Here we find them, turn resolved ones into chips in rendered
// HTML, and spot the one being typed for autocomplete.
//
// One rule, shared with the server (crates/oxidocket/tests/fixtures/mentions.json
// holds the vectors both test suites run): `@` plus a username at a word
// boundary, outside code. Escaped `\@` is not a mention; link text is.

import { trimBack } from './bareLinks.js';
import { fenceTracker } from './codeFences.js';
import { codeSpans } from './codeSpans.js';

// A mention starts at a boundary (not inside a word, e-mail address or path).
// U+E000 marks an escaped `\@` while rendering (see protectEscapes).
const MENTION = /(^|[^\w@.\\/-])@([A-Za-z0-9][A-Za-z0-9._-]*)/g;
const ESCAPED = '';
const trimTail = (name) => name.slice(0, trimBack(name, name.length, '._-'));

/**
 * Rebuild `source`, passing each piece of prose (outside fenced or indented
 * code blocks and code spans) through `fn`.
 */
function mapProse(source, fn) {
  const track = fenceTracker();
  // An indented line is code after a blank line or more code, but not in a list.
  let list = false;
  let afterBlank = true;
  let code = false;
  const isIndentedCode = (line) => {
    const blank = !line.trim();
    const indented = /^(?: {4}|\t)/.test(line);
    if (!blank) {
      code = indented && !list && (afterBlank || code);
      if (!indented) list = /^ {0,3}(?:[-*+]|\d{1,9}[.)])(?:[ \t]|$)/.test(line) || (list && (!afterBlank || line.startsWith(' ')));
    }
    afterBlank = blank;
    return code;
  };
  return String(source)
    .split('\n')
    .map((line) => {
      if (track(line)) {
        afterBlank = true;
        return line;
      }
      if (isIndentedCode(line)) return line;
      return codeSpans(line)
        .map(({ text, code }) => (code ? text : fn(text)))
        .join('');
    })
    .join('\n');
}

/** The mentions in a piece of prose: the index of each `@` and the name after it. */
export function* findMentions(text) {
  for (const m of text.matchAll(MENTION)) {
    const name = trimTail(m[2]);
    if (name.length >= 2) yield { start: m.index + m[1].length, name };
  }
}

/** Lowercased usernames mentioned in `source`, outside code (deduplicated, sorted). */
export function mentionNames(source) {
  if (!source || !source.includes('@')) return [];
  const names = new Set();
  mapProse(source, (text) => {
    for (const { name } of findMentions(text)) names.add(name.toLowerCase());
    return text;
  });
  return [...names].sort();
}

/**
 * Mark escaped `\@` (outside code) so the rendered `@` is never made a chip;
 * the marker is removed again by linkMentions.
 */
export const protectEscapes = (source) => (source.includes('\\@') ? mapProse(source, (t) => t.replaceAll('\\@', `${ESCAPED}@`)) : source);

/**
 * Replace resolved mentions in rendered (already sanitised) HTML with chips.
 * Text inside code is left alone; link text counts (as on the server). `lookup(name)` returns the user
 * for a lowercased username, or nothing (not mentionable: plain text).
 * @param {DocumentFragment|Element} root
 * @param {(name: string) => any} lookup
 */
export function linkMentions(root, lookup) {
  const doc = root.ownerDocument ?? /** @type {Document} */ (root);
  const walker = doc.createTreeWalker(root, 4 /* NodeFilter.SHOW_TEXT */);
  const nodes = [];
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    if (n.nodeValue?.includes('@') && !n.parentElement?.closest('code, pre')) nodes.push(n);
  }
  const marked = [];
  for (const node of nodes) {
    const text = node.nodeValue;
    const frag = doc.createDocumentFragment();
    let last = 0;
    let changed = false;
    for (const { start: at, name } of findMentions(text)) {
      const user = lookup(name.toLowerCase());
      if (!user) continue;
      frag.append(text.slice(last, at));
      const chip = doc.createElement('span');
      chip.className = 'mention';
      chip.textContent = `@${name}`;
      chip.title = user.display_name && user.display_name !== user.username ? `${user.display_name} (@${user.username})` : `@${user.username}`;
      frag.append(chip);
      last = at + 1 + name.length;
      changed = true;
    }
    if (!changed) continue;
    frag.append(text.slice(last));
    node.replaceWith(frag);
  }
  // Drop the escape markers (protectEscapes) wherever they ended up.
  const sweep = doc.createTreeWalker(root, 4);
  for (let n = sweep.nextNode(); n; n = sweep.nextNode()) if (n.nodeValue.includes(ESCAPED)) marked.push(n);
  for (const n of marked) n.nodeValue = n.nodeValue.replaceAll(ESCAPED, '');
}

/**
 * The mention being typed just before the caret: `{ start, query }` where
 * `start` is the index of the `@`, or null.
 */
export function mentionAtCaret(value, caret) {
  const before = value.slice(0, caret);
  const m = /(^|[^\w@.\\/`-])@([A-Za-z0-9._-]{0,40})$/.exec(before);
  if (!m) return null;
  return { start: m.index + m[1].length, query: m[2] };
}

/**
 * Insert `@username` for the mention being typed, with a space after it
 * unless a space or punctuation follows already; returns the new value and
 * the caret (after the space, if there is one).
 */
export function insertMention(value, { start, query }, username) {
  const end = start + 1 + query.length;
  const rest = value.slice(end);
  const spaced = /^\s/.test(rest);
  const punctuated = /^[.,;:!?)\]}'"]/.test(rest);
  const insert = `@${username}${spaced || punctuated ? '' : ' '}`;
  return { value: value.slice(0, start) + insert + rest, caret: start + insert.length + (spaced ? 1 : 0) };
}
