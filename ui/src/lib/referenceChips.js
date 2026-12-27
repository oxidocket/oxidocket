// SPDX-License-Identifier: MPL-2.0

// Links to pages and issue keys in a rendered text, with the title and status
// they have now. The words of the author always stand: others can change a
// title, never a sentence. So a title is in the tooltip of a link, beside an
// issue key, and in the text only where a bare address would stand alone. This works on
// the document the sanitized Markdown became, with DOM calls only: a title is
// never read as HTML. What is not resolved stays, or becomes again, exactly
// what was written, and `asWritten` gives that for a copy.
import { icons } from '../components/icons.js';
import { fileInHref, findIssueKeys, isAddressOf, pageInHref } from './references.js';
import { cleanTitle } from './text.js';

/** Longer titles are cut; the whole one is in the tooltip. */
const MOST = 80;
/** Where also a key or an address keeps its text: headings are linked by it, and columns sorted. */
const KEEPS_WORDS = 'h1, h2, h3, h4, h5, h6, th, td';

/** Whether there is nothing else in the paragraph or list item of `a`, where a list may follow. */
function standsAlone(a) {
  let at = a;
  do {
    for (const other of at.parentElement?.childNodes ?? []) if (other !== at && !(other.matches ? other.matches('ul, ol, input') : !other.nodeValue.trim())) return false;
    at = at.parentElement;
  } while (at?.matches('strong, em, del'));
  return !!at?.matches('p, li');
}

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
export const issueInWords = (issue) => `${issue.key} ${cleanTitle(issue.summary)} (${issue.status.name})`;

/** What a chip says after the key. */
export const issueNow = (issue) => [el('span', 'ref-title', refTitle(cleanTitle(issue.summary))), ' ', el('span', 'ref-status', issue.status.name)];

/** An issue key as a link; with its title unless the words around it must stay. */
function issueChip(written, issue, bare) {
  const a = el('a', `ref ref-issue ${statusClass(issue)}`);
  a.href = `/issues/${encodeURIComponent(issue.key)}`;
  a.title = issueInWords(issue);
  a.dataset.issue = issue.key;
  a.dataset.written = written;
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

/** What a tooltip says about a page. */
export const pageInWords = (card, place) => `${cleanTitle(card.title)} (${place(card)})`;

/** A link to a page. */
class PageLink {
  #a;
  #before;
  #was = '';
  constructor(a, id) {
    this.#a = a;
    this.id = id;
    const words = a.textContent;
    /** The address, if that is all there is to read. In a sentence it stays: a title could change what that says. */
    this.address = isAddressOf(words, id) && standsAlone(a) && !a.closest(KEEPS_WORDS) && !a.querySelector('img, code') ? words : null;
    this.icon = !a.querySelector('img, code') && !a.closest('h1, h2, h3, h4, h5, h6');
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
        for (const name of ['page', 'written', 'title']) delete a.dataset[name];
        for (const [name, value] of this.#before.attrs) value === null ? a.removeAttribute(name) : a.setAttribute(name, value);
        return a.replaceChildren(...this.#before.inside);
      }
      a.dataset.page = this.id;
      if (this.address) a.dataset.written = this.address;
      const inside = this.address ? [refTitle(cleanTitle(card.title))] : this.#before.inside;
      a.replaceChildren(...(this.icon ? [pageIcon()] : []), el('span', 'ref-title', ...inside));
      const [[, title]] = this.#before.attrs;
      if (title) a.dataset.title = title;
      a.title = [title, pageInWords(card, place)].filter(Boolean).join('\n');
      // It is a place in this app.
      a.removeAttribute('target');
      a.removeAttribute('rel');
    };
  }
}

/** Stands for an image whose file is not there. @param {string} alt */
export function goneImage(alt) {
  const box = el('span', 'gone image-chip', `Image: ${alt || 'untitled'} (not available)`);
  box.dataset.gone = alt;
  return box;
}
/** What the card of a file says when that is not there. */
export const goneNote = (words = 'Not available') => el('span', 'gone-note', words);

/** An image or a link of a file. Without the file there is nothing to press, and its name stays. */
class FileSpot {
  #now;
  #was = false;
  constructor(node, id) {
    this.node = node;
    this.#now = node;
    this.id = id;
    /** It did not load, whatever the server says. */
    this.failed = false;
  }
  show({ gone }) {
    const is = this.failed || gone(this.id);
    if (is === this.#was) return null;
    this.#was = is;
    return () => {
      const { node } = this;
      const hadFocus = document.activeElement === node;
      let next;
      if (node.nodeName === 'IMG') {
        // A copy is loaded again.
        if (!is) this.node = node.cloneNode();
        next = is ? goneImage(node.alt) : this.node;
      } else if (is) {
        const card = !!node.closest('.md-file');
        next = el('span', 'gone', ...node.childNodes, ...(card ? [] : [' ']), goneNote(card ? undefined : '(not available)'));
        // For its preview, when it comes back.
        next.dataset.file = this.id;
      } else {
        this.#now.querySelector(':scope > .gone-note').remove();
        node.replaceChildren(...this.#now.childNodes);
        next = node;
      }
      this.#now.replaceWith(next);
      this.#now = next;
      if (!is || !hadFocus) return;
      next.tabIndex = -1;
      next.focus({ preventScroll: true });
    };
  }
}

/**
 * Turn the chips in a copy of a rendered text back into what was written: keys,
 * and links with their own words, address and tooltip. The copy can come from
 * the clipboard, so a chip counts only as what it can be.
 * @template {ParentNode} T @param {T} copy @returns {T}
 */
export function asWritten(copy) {
  for (const a of /** @type {NodeListOf<HTMLElement>} */ (copy.querySelectorAll('a[data-issue]'))) {
    const written = a.dataset.written ?? a.dataset.issue;
    const [key] = findIssueKeys(written);
    if (key?.end === written.length && !key.start) a.replaceWith(written);
  }
  for (const a of /** @type {NodeListOf<HTMLElement>} */ (copy.querySelectorAll('a[data-page]'))) {
    const { page, written, title } = a.dataset;
    if (written && isAddressOf(written, page) && pageInHref(a.getAttribute('href')) === page) a.textContent = written;
    else {
      a.querySelector('.ref-icon')?.remove();
      const words = a.querySelector('.ref-title');
      words?.replaceWith(...words.childNodes);
    }
    for (const name of ['class', 'title', 'data-page', 'data-written', 'data-title']) a.removeAttribute(name);
    if (title) a.title = title;
  }
  for (const box of /** @type {NodeListOf<HTMLElement>} */ (copy.querySelectorAll('.gone'))) {
    box.querySelector(':scope > .gone-note')?.remove();
    // The space before the note.
    if (box.lastChild?.nodeValue === ' ') box.lastChild.remove();
    box.replaceWith(...(box.dataset.gone === undefined ? box.childNodes : [box.dataset.gone]));
  }
  return copy;
}

/**
 * What in `root` can become a chip.
 * @param {Element} root
 * @returns {{ issues: Set<string>, pages: Set<string>, files: Set<string>, failed: (image: EventTarget | null) => boolean, show: (lookup: { issue: (key: string) => any, page: (id: string) => any, place: (card: any) => string, gone: (file: string) => boolean }) => (() => void) | null }}
 *   `issues`, `pages`: what to look up; `files`: those it names. `failed`: an image did not load; whether it is one of ours. `show` gives what brings the document
 *   up to date, or null if it is.
 */
export function chipsIn(root) {
  const issues = new Set();
  const pages = new Set();
  const files = new Set();
  const spots = [];
  // What a preview shows is not the text's.
  const all = (what) => [...root.querySelectorAll(what)].filter((node) => !node.closest('.md-file-view'));
  // Images before the links that they are in.
  for (const node of [...all('img[src]'), ...all('a[href]')]) {
    const id = fileInHref(node.getAttribute(node.nodeName === 'IMG' ? 'src' : 'href'));
    if (!id) continue;
    files.add(id);
    spots.push(new FileSpot(node, id));
  }
  for (const a of all('a[href]')) {
    const id = pageInHref(a.getAttribute('href'));
    if (!id) continue;
    pages.add(id);
    spots.push(new PageLink(a, id));
  }
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    if (!node.nodeValue.includes('-') || node.parentElement?.closest('a, code, pre, .mention, .md-file-view')) continue;
    const keys = [...findIssueKeys(node.nodeValue)];
    if (!keys.length) continue;
    keys.forEach((k) => issues.add(k.key));
    spots.push(new Prose(node, keys));
  }
  return {
    issues,
    pages,
    files,
    failed(image) {
      const spot = spots.find((s) => s instanceof FileSpot && s.node === image);
      if (spot) spot.failed = true;
      return !!spot;
    },
    show(lookup) {
      const changes = spots.map((spot) => spot.show(lookup)).filter(Boolean);
      return changes.length ? () => changes.forEach((change) => change()) : null;
    },
  };
}
