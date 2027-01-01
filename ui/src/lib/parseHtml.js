// SPDX-License-Identifier: MPL-2.0

// HTML that others wrote, as nodes to look at: from the clipboard, and
// character references. They are in a document of their own, where no scripts
// run and nothing loads. The policy takes any string, so it stays in here: give
// out only nodes, and never put them into the page.
import { createPolicy } from './trustedTypes.js';

const policy = createPolicy('oxidocket-parse', { createHTML: (html) => html });

/** @param {string} html a whole page, or a part of one */
export const parseDocument = (html) => new DOMParser().parseFromString(policy.createHTML(html), 'text/html');

/** @param {string} html a part of a page, which may begin with a row of a table @returns {HTMLTemplateElement} */
export function parsePart(html) {
  const holder = document.createElement('template');
  holder.innerHTML = policy.createHTML(html);
  return holder;
}
