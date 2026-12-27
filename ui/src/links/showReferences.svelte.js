// SPDX-License-Identifier: MPL-2.0

// An attachment for a rendered text (issues/Markdown.svelte): links to pages
// and issue keys show what they lead to, as it is now, and files whether they
// are there (lib/referenceChips.js).
import { untrack } from 'svelte';
import './copying.js';
import { openIssue } from '../issues/jump.js';
import { keepPlace } from '../lib/keepPlace.js';
import { chipsIn } from '../lib/referenceChips.js';
import { fileInHref } from '../lib/references.js';
import { shouldIntercept } from '../lib/router.js';
import { placeOf } from '../pages/cards.js';
import { isGone, issueRef, pageRef, refsKnown, showRefs } from '../state/references.svelte.js';
import { openFile } from './openFile.js';

/** A text waits this long (ms) at most for what it refers to; then it shows as written. */
const PATIENCE = 250;

/** @param {() => string} html what the text was rendered from: its chips go with it */
export const showReferences = (html) => (/** @type {HTMLElement} */ root) => {
  void html();
  const chips = chipsIn(root);
  if (!chips.issues.size && !chips.pages.size && !chips.files.size) return;
  const stop = showRefs(chips);

  // The words change length and may take another line. Not under the eyes of
  // someone who reads: a new text shows once its chips are known, and what
  // comes later moves only what is below the place they are at.
  const show = () => root.classList.remove('waits');
  root.classList.toggle('waits', !untrack(() => refsKnown(chips)));
  const patience = setTimeout(show, PATIENCE);
  const update = () => {
    const change = chips.show({ issue: issueRef, page: pageRef, place: placeOf, gone: isGone });
    if (change) untrack(() => keepPlace(root, change));
  };
  $effect(() => {
    update();
    if (refsKnown(chips)) show();
  });
  /** An image that does not load says so. (The event does not bubble.) @param {Event} e */
  const onerror = (e) => chips.failed(e.target) && untrack(update);
  root.addEventListener('error', onerror, true);

  /** An issue opens beside the page you read. @param {MouseEvent} e */
  const open = (e) => {
    const a = /** @type {Element} */ (e.target).closest?.('a.ref-issue');
    if (!a || !shouldIntercept(e, a, location.origin)) return;
    e.preventDefault();
    const { issue, leads } = /** @type {HTMLElement} */ (a).dataset;
    openIssue(issue ?? leads);
  };
  /** With any key and button, but for the one that opens a menu. @param {MouseEvent} e */
  const openFiles = (e) => {
    const a = e.button < 2 && !e.defaultPrevented && /** @type {Element} */ (e.target).closest?.('a[href]');
    const id = a && fileInHref(a.getAttribute('href'));
    if (!id) return;
    e.preventDefault();
    // Safari does not focus what you press: whoever cannot see the answer hears it there.
    a.focus({ preventScroll: true });
    openFile(id, (a.querySelector('.md-file-name') ?? a).textContent.trim());
  };
  root.addEventListener('click', open);
  root.addEventListener('click', openFiles);
  root.addEventListener('auxclick', openFiles);
  return () => {
    stop();
    show();
    clearTimeout(patience);
    root.removeEventListener('error', onerror, true);
    root.removeEventListener('click', open);
    root.removeEventListener('click', openFiles);
    root.removeEventListener('auxclick', openFiles);
  };
};
