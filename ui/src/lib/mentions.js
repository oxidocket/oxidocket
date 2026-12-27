// SPDX-License-Identifier: MPL-2.0

// @mentions in Markdown. They are stored as plain text ("@ada") so the
// Markdown stays portable; the server notifies mentioned people who can see
// the project. Here we find them, turn resolved ones into chips in rendered
// HTML, and spot the one being typed for autocomplete.
//
// One rule, shared with the server (crates/oxidocket/tests/fixtures/mentions.json
// and markdown_references.json hold the vectors both test suites run): `@` plus a
// username at a word boundary, outside code. Escaped `\@` is not a mention; link text is.

import { isBareLink, trimBack } from './bareLinks.js';
import { decodeReferences, stripBidi } from './text.js';

// A mention starts at a boundary (not inside a word, e-mail address or path);
// a `_` before it is a mark, or looks like one.
// U+E000 marks an escaped `\@` while rendering (ESCAPED_AT).
const MENTION = /(?<![A-Za-z0-9@.\\/\uE000-])@([A-Za-z0-9][A-Za-z0-9._-]*)/g;
/** How an escaped `\@` comes out of the renderer: linkMentions leaves it a plain `@`. */
export const ESCAPED_AT = '\uE000@';
const trimTail = (name) => name.slice(0, trimBack(name, name.length, '._-'));

/** The mentions in a piece of prose: the index of each `@` and the name after it. */
export function* findMentions(text) {
  for (const m of text.matchAll(MENTION)) {
    const name = trimTail(m[1]);
    if (name.length >= 2) yield { start: m.index, name };
  }
}

/**
 * Lowercased usernames that `source` may mention (deduplicated, sorted): what
 * to look up before it is rendered. All that become chips are in it, and some
 * that stand in code, which only the renderer can tell.
 */
export function mentionNames(source) {
  if (!source || !/[@&]/.test(source)) return [];
  const text = stripBidi(source);
  // In raw HTML a backslash or `&#64;` is itself.
  const read = decodeReferences(text.replace(/\\([!-/:-@[-`{-~])/g, (_, c) => (c === '@' ? ESCAPED_AT : c)));
  // `@adahttps://x.io` is a name and an address, however odd.
  const parts = [text, read, ...read.split(/(?=https?:\/\/|www\.)/i)];
  const names = parts.flatMap((part) => [...findMentions(part)].map(({ name }) => name.toLowerCase()));
  // A `_` beside punctuation can be a mark, and end the name: `_@ada_.`, `@ada-_x_`.
  const shorter = (name) => [...name.matchAll(/_[.-]|[.-]_/g)].slice(0, 8).map((m) => trimTail(name.slice(0, m.index)));
  return [...new Set(names.flatMap((name) => [name, ...shorter(name)]))].filter((name) => name.length >= 2).sort();
}

/**
 * Replace resolved mentions in rendered (already sanitised) HTML with chips.
 * Text inside code and addresses is left alone; the words of a link count (as
 * on the server). `lookup(name)` returns the user for a lowercased username, or nothing (not mentionable: plain text).
 * @param {DocumentFragment|Element} root
 * @param {(name: string) => any} lookup
 */
export function linkMentions(root, lookup) {
  const doc = root.ownerDocument ?? /** @type {Document} */ (root);
  const walker = doc.createTreeWalker(root, 4 /* NodeFilter.SHOW_TEXT */);
  const nodes = [];
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    if (n.nodeValue?.includes('@') && !n.parentElement?.closest('code, pre') && !isBareLink(n.parentElement?.closest('a')?.textContent ?? '')) nodes.push(n);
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
  // The escape markers have done their work.
  const sweep = doc.createTreeWalker(root, 4);
  for (let n = sweep.nextNode(); n; n = sweep.nextNode()) if (n.nodeValue.includes(ESCAPED_AT)) marked.push(n);
  for (const n of marked) n.nodeValue = n.nodeValue.replaceAll(ESCAPED_AT, '@');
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
