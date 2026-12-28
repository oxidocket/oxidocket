// SPDX-License-Identifier: MPL-2.0

// Something above the line you read grows or shrinks: what you read stays
// where it is on the screen.

const scrolls = (el) => /auto|scroll/.test(getComputedStyle(el).overflowY) && el.scrollHeight > el.clientHeight;

/** What scrolls `el`: a panel, or the page. @param {Element} el @returns {Element} */
export function scrollerOf(el) {
  for (let up = el.parentElement; up && up !== document.body; up = up.parentElement) if (scrolls(up)) return up;
  return document.scrollingElement ?? document.documentElement;
}

/**
 * For something you write in that is about to be replaced: returns what puts
 * it back to its height on the screen. If you had scrolled away from it, the
 * page stays where it is.
 * @param {Element} el what stays in the page around it @param {() => number | undefined} topOf where the caret is
 */
export function holdPlace(el, topOf) {
  const scroller = scrollerOf(el);
  const { scrollTop } = scroller;
  const top = topOf();
  const isSeen = top >= 0 && top <= innerHeight;
  return () => {
    const by = isSeen ? topOf() - top : scrollTop - scroller.scrollTop;
    if (by) scroller.scrollBy({ top: by, behavior: 'instant' });
  };
}

/**
 * Change `root` with the reader's place in it, or below it, kept.
 * @param {Element} root @param {() => void} change
 */
export function keepPlace(root, change) {
  const scroller = scrollerOf(root);
  const top = scroller === document.scrollingElement ? 0 : scroller.getBoundingClientRect().top;
  const box = root.getBoundingClientRect();
  // All of it is still to come: what is above does not move.
  if (box.top >= top || !scroller.scrollTop) return change();
  const blocks = [...root.children];
  const seen = blocks.find((b) => b.getBoundingClientRect().bottom > top);
  // The end of the text, if it is all above.
  const at = () => (seen ? seen.getBoundingClientRect().top : root.getBoundingClientRect().bottom);
  const before = at();
  change();
  const moved = at() - before;
  if (moved) scroller.scrollBy({ top: moved, behavior: 'instant' });
}
