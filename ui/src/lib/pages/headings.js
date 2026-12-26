// SPDX-License-Identifier: MPL-2.0

// Links inside the text of a page. This works on the document the sanitized
// Markdown became (issues/Markdown.svelte), with DOM calls only: nothing is
// turned into HTML and parsed again.

import { freeSlug, slugify } from './paths.js';

// Never the bare name: a heading "main" must not become the page's #main.
const ID = 'section-';
const HEADINGS = 'h1, h2, h3, h4, h5, h6';
// The app's own addresses, which open in this tab.
const APP = /^\/(p|projects|issues|u)\//;

/** @typedef {{ slug: string, text: string, level: number }} Heading */

/** Give every heading a name to link to, and a link to itself. @param {Element} root @returns {Heading[]} */
export function linkHeadings(root) {
  const headings = [...root.querySelectorAll(HEADINGS)];
  // The page's title is the h1: a text that uses `#` itself moves down a level.
  const down = headings.some((h) => h.tagName === 'H1');
  const taken = new Set();
  return headings.map((h) => {
    const own = h.querySelector(':scope > a.anchor');
    own?.remove();
    const text = h.textContent.trim();
    const slug = freeSlug(slugify(text), taken);
    taken.add(slug);
    h.id = ID + slug;
    const level = Number(h.tagName[1]);
    if (down) h.setAttribute('aria-level', String(Math.min(6, level + 1)));
    const a = document.createElement('a');
    a.className = 'anchor';
    a.href = `#${slug}`;
    a.setAttribute('aria-label', `Link to “${text}”`);
    h.append(a);
    return { slug, text, level };
  });
}

/** The heading a fragment (`#install`) names, or null. */
export function findSection(root, hash) {
  let name;
  try {
    name = decodeURIComponent(hash.replace(/^#/, ''));
  } catch {
    return null;
  }
  return name ? ([...root.querySelectorAll(HEADINGS)].find((h) => h.id === ID + name) ?? null) : null;
}

/** Links to the app itself open here instead of in a new tab. @param {Element} root */
export function linkPages(root) {
  for (const a of root.querySelectorAll('a[target]')) if (a.origin === location.origin && APP.test(a.pathname)) a.removeAttribute('target');
}

/** Code and tables wider than the text scroll sideways, by keyboard, too. @param {Element} root */
export function reachScrolling(root) {
  for (const el of root.querySelectorAll('pre, table')) {
    if (el.scrollWidth > el.clientWidth) el.setAttribute('tabindex', '0');
    else el.removeAttribute('tabindex');
  }
}
