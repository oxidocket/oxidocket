// SPDX-License-Identifier: MPL-2.0

// An attachment for a rendered text (issues/Markdown.svelte): links to pages
// and issue keys show what they lead to, as it is now (lib/referenceChips.js).
import { untrack } from 'svelte';
import { openIssue } from '../issues/jump.js';
import { keepPlace } from '../lib/keepPlace.js';
import { chipsIn } from '../lib/referenceChips.js';
import { shouldIntercept } from '../lib/router.js';
import { placeOf } from '../pages/cards.js';
import { issueRef, pageRef, refsKnown, showRefs } from '../state/references.svelte.js';

/** A text waits this long (ms) at most for what it refers to; then it shows as written. */
const PATIENCE = 250;

/** @param {() => string} html what the text was rendered from: its chips go with it */
export const showReferences = (html) => (/** @type {HTMLElement} */ root) => {
  void html();
  const chips = chipsIn(root);
  if (!chips.issues.size && !chips.pages.size) return;
  const stop = showRefs(chips);

  // The words change length and may take another line. Not under the eyes of
  // someone who reads: a new text shows once its chips are known, and what
  // comes later moves only what is below the place they are at.
  const show = () => root.classList.remove('waits');
  root.classList.toggle('waits', !untrack(() => refsKnown(chips)));
  const patience = setTimeout(show, PATIENCE);
  $effect(() => {
    const change = chips.show({ issue: issueRef, page: pageRef, place: placeOf });
    if (change)
      untrack(() =>
        keepPlace(root, () => {
          change();
          // Who read the words before reads them again (tables/TableReader.svelte).
          root.dispatchEvent(new CustomEvent('reworded'));
        }),
      );
    if (refsKnown(chips)) show();
  });

  /** An issue opens beside the page you read. @param {MouseEvent} e */
  const open = (e) => {
    const a = /** @type {Element} */ (e.target).closest?.('a[data-issue]');
    if (!a || !shouldIntercept(e, a, location.origin)) return;
    e.preventDefault();
    openIssue(/** @type {HTMLElement} */ (a).dataset.issue);
  };
  root.addEventListener('click', open);
  return () => {
    stop();
    show();
    clearTimeout(patience);
    root.removeEventListener('click', open);
  };
};
