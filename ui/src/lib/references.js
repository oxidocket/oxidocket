// SPDX-License-Identifier: MPL-2.0

// The pages and issues that a text refers to: links to `/p/<short id>` and
// issue keys. The same rules as on the server (src/work/markdown_refs.rs),
// which keeps what mentions what; tests/fixtures/markdown_blocks.json holds
// the vectors for both.
import { parsePath } from './pages/paths.js';

/** A key as a whole word, in capitals: `oxi-4` is a word like any other. */
const KEY = /(?<![A-Za-z0-9_])([A-Z][A-Z0-9]{1,9})-(\d{1,18})(?![A-Za-z0-9_])/g;

/** The issue keys in a piece of prose, and where they are. @returns {Generator<{ start: number, end: number, key: string }>} */
export function* findIssueKeys(text) {
  for (const m of text.matchAll(KEY)) {
    const number = m[2].replace(/^0+/, '');
    if (number) yield { start: m.index, end: m.index + m[0].length, key: `${m[1]}-${number}` };
  }
}

/** The page an address of ours leads to, by the permanent link. @param {string|null|undefined} href @returns {string|null} its short id */
export function pageInHref(href) {
  if (!href) return null;
  let to;
  try {
    // As the browser reads it: judged by its shape, `/\host` would be ours.
    to = new URL(href, location.href);
  } catch {
    return null;
  }
  if (to.origin !== location.origin || to.username || to.password) return null;
  return parsePath(to.pathname)?.permanent ?? null;
}

/** Whether the text of a link to page `id` is only its address: then its author chose no words for it. */
export const isAddressOf = (text, id) => !!id && /^\s*(?:https?:\/\/|\/)[^\s#]+\s*$/i.test(text) && pageInHref(text.trim()) === id;
