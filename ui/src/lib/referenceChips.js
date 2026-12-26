// SPDX-License-Identifier: MPL-2.0

// Links to pages and issue keys in a rendered text, shown with the title and
// status they have now. This works on the document the sanitized Markdown
// became, with DOM calls only: a title is never read as HTML. What is not
// resolved stays, or becomes again, exactly what was written.
import { icons } from '../components/icons.js';
import { findIssueKeys, pageInHref } from './references.js';
import { stripBidi } from './text.js';

/** Longer titles are cut; the whole one is in the tooltip. */
const MOST = 80;
/** Where the words must stay as they are: headings are linked by them, and columns sorted. */
const KEEPS_WORDS = 'h1, h2, h3, h4, h5, h6, th, td';

export const el = (tag, className, ...inside) => {
  const node = document.createElement(tag);
  node.className = className;
  node.append(...inside);
  return node;
};

export function pageIcon() {
  const box = document.createElement('template');
  // Our own markup, not a text's.
  box.innerHTML = `<svg class="ref-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false">${icons.page}</svg>`;
  return box.content.firstChild;
}

/** A title as a chip shows it. */
export const refTitle = (title) => {
  const letters = [...title];
  return letters.length > MOST ? `${letters.slice(0, MOST - 1).join('').trimEnd()}…` : title;
};
const STATUS = { todo: 'todo', in_progress: 'doing', done: 'done' };
export const statusClass = (issue) => `is-${STATUS[issue.status.category] ?? 'todo'}`;
/** What a tooltip says about an issue. */
export const issueInWords = (issue) => `${issue.key} ${stripBidi(issue.summary)} (${issue.status.name})`;

/** What a chip says after the key. */
export const issueNow = (issue) => [el('span', 'ref-title', refTitle(stripBidi(issue.summary))), ' ', el('span', 'ref-status', issue.status.name)];

/** An issue key as a link; with its title unless the words around it must stay. */
function issueChip(written, issue, bare) {
  const a = el('a', `ref ref-issue ${statusClass(issue)}`);
  a.href = `/issues/${encodeURIComponent(issue.key)}`;
  a.title = issueInWords(issue);
  a.dataset.issue = issue.key;
  if (bare) {
    a.classList.add('ref-bare');
    a.append(written);
  } else a.append(el('span', 'ref-key', issue.key), ' ', ...issueNow(issue));
  return a;
}

/** A text with issue keys in it. */
class Prose {
  #text;
  #now;
  #was = '';
  constructor(node, keys) {
    this.#text = node;
    this.#now = [node];
    this.keys = keys;
    this.bare = !!node.parentElement?.closest(KEEPS_WORDS);
  }
  show({ issue }) {
    const found = this.keys.map((k) => ({ ...k, issue: issue(k.key) }));
    const is = JSON.stringify(found.map(({ issue: i }) => i && [i.summary, i.status]));
    if (is === this.#was) return null;
    this.#was = is;
    return () => {
      const text = this.#text.nodeValue;
      const next = [];
      let at = 0;
      for (const { start, end, issue: i } of found) {
        if (!i) continue;
        if (start > at) next.push(document.createTextNode(text.slice(at, start)));
        next.push(issueChip(text.slice(start, end), i, this.bare));
        at = end;
      }
      if (!at) next.push(this.#text);
      else if (at < text.length) next.push(document.createTextNode(text.slice(at)));
      this.#now[0].before(...next);
      for (const node of this.#now) if (!next.includes(node)) node.remove();
      this.#now = next;
    };
  }
}

/** A link to a page. */
class PageLink {
  #a;
  #before;
  #was = '';
  constructor(a, id) {
    this.#a = a;
    this.id = id;
    this.#before = { inside: [...a.childNodes], attrs: ['title', 'target', 'rel'].map((name) => [name, a.getAttribute(name)]) };
  }
  show({ page, place }) {
    const card = page(this.id);
    const is = card ? JSON.stringify([card.title, place(card)]) : '';
    if (is === this.#was) return null;
    this.#was = is;
    return () => {
      const a = this.#a;
      a.classList.toggle('ref', !!card);
      a.classList.toggle('ref-page', !!card);
      if (!card) {
        if (!a.classList.length) a.removeAttribute('class');
        for (const [name, value] of this.#before.attrs) value === null ? a.removeAttribute(name) : a.setAttribute(name, value);
        return a.replaceChildren(...this.#before.inside);
      }
      const title = stripBidi(card.title);
      a.replaceChildren(pageIcon(), el('span', 'ref-title', refTitle(title)));
      a.title = `${title} (${place(card)})`;
      // It is a place in this app.
      a.removeAttribute('target');
      a.removeAttribute('rel');
    };
  }
}

/** Whether a link says what is behind it and no more: not a section of it, nor a picture or code, nor part of a heading. */
const isPlainLink = (a) => !a.hash && !a.querySelector('img, code') && !a.closest('h1, h2, h3, h4, h5, h6');

/**
 * What in `root` can become a chip.
 * @param {Element} root
 * @returns {{ issues: Set<string>, pages: Set<string>, show: (lookup: { issue: (key: string) => any, page: (id: string) => any, place: (card: any) => string }) => (() => void) | null }}
 *   `issues`, `pages`: what to look up. `show` gives what brings the document
 *   up to date, or null if it is.
 */
export function chipsIn(root) {
  const issues = new Set();
  const pages = new Set();
  const spots = [];
  for (const a of root.querySelectorAll('a[href]')) {
    const id = pageInHref(a.getAttribute('href'));
    if (!id) continue;
    pages.add(id);
    if (isPlainLink(a)) spots.push(new PageLink(a, id));
  }
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (!node.nodeValue.includes('-') || node.parentElement?.closest('a, code, pre, .mention')) continue;
    const keys = [...findIssueKeys(node.nodeValue)];
    if (!keys.length) continue;
    keys.forEach((k) => issues.add(k.key));
    spots.push(new Prose(node, keys));
  }
  return {
    issues,
    pages,
    show(lookup) {
      const changes = spots.map((spot) => spot.show(lookup)).filter(Boolean);
      return changes.length ? () => changes.forEach((change) => change()) : null;
    },
  };
}
