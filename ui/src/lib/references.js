// SPDX-License-Identifier: MPL-2.0

// The pages and issues that a text refers to: links to their addresses and
// issue keys. The same rules as on the server (src/work/markdown_refs.rs),
// which keeps what mentions what; tests/fixtures/markdown_blocks.json holds
// the vectors for both.
import { fileIdIn } from './attachments.js';
import { findMentions } from './mentions.js';
import { shortIdIn } from './pages/paths.js';
import { matchRoute } from './router.js';
import { routes } from '../routes.js';

/** A key as a whole word, in capitals: `oxi-4` is a word like any other. A `_` beside it is a mark, or looks like one, unless the word goes on after it. */
const KEY = /(?=[A-Z])(?<![A-Za-z0-9]_*)([A-Z][A-Z0-9]{1,9})-(\d{1,18})(?!_*[A-Za-z0-9])/g;

/** The issue keys in a piece of prose, and where they are; `@team-OXI-1` is a name. @returns {Generator<{ start: number, end: number, key: string }>} */
export function* findIssueKeys(text) {
  const names = findMentions(text);
  let name = names.next().value;
  for (const m of text.matchAll(KEY)) {
    while (name && name.start + name.name.length < m.index) name = names.next().value;
    const number = m[2].replace(/^0+/, '');
    if (number && !(name?.start < m.index)) yield { start: m.index, end: m.index + m[0].length, key: `${m[1]}-${number}` };
  }
}

/** The path of an address of ours, or null for any other. @param {string|null|undefined} href */
function ownPath(href) {
  if (!href) return null;
  let to;
  try {
    // As the browser reads it: judged by its shape, `/\host` would be ours.
    to = new URL(href, location.href);
  } catch {
    return null;
  }
  if (to.origin !== location.origin || to.username || to.password) return null;
  return to.pathname;
}

/** The page an address of ours leads to, by the short id in it. @param {string|null|undefined} href @returns {string|null} */
export function pageInHref(href) {
  const path = ownPath(href);
  return path === null ? null : shortIdIn(path);
}

/** The issue an address of ours leads to. @param {string|null|undefined} href @returns {string|null} its key */
export function issueInHref(href) {
  const path = ownPath(href);
  const match = path === null ? null : matchRoute(routes, path);
  if (match?.route.name !== 'issue') return null;
  const [key] = findIssueKeys(match.params.key);
  return key?.start === 0 && key.end === match.params.key.length ? key.key : null;
}

/** What of ours an address leads to: the short id of a page or the key of an issue. @param {string|null|undefined} href */
export const refInHref = (href) => pageInHref(href) ?? issueInHref(href);

/** The file an address of ours leads to. @param {string|null|undefined} href @returns {string|null} its id */
export const fileInHref = (href) => fileIdIn(ownPath(href));

/** Whether the text of a link to page or issue `id` is only its address: then its author chose no words for it. */
export const isAddressOf = (text, id) => !!id && /^\s*(?:https?:\/\/|\/)[^\s#]+\s*$/i.test(text) && refInHref(text.trim()) === id;
