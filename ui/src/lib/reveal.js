// SPDX-License-Identifier: MPL-2.0

// The caret stays in view: below the bars that stand over the page, and above
// a keyboard on the screen. A screen whose bars reach further down than the
// top bar says how far with `--covered` (styles/base.css): then the browser
// keeps clear of them by itself. The editor scrolls on its own, and asks here.
// A dialog or a panel scrolls by itself, between its header and its footer.
import { scrollerOf } from './keepPlace.js';

/** Say how far down (px) the bars of this screen reach below the top bar. Returns how to take it back. @param {number} height */
export function cover(height) {
  const { style } = document.documentElement;
  style.setProperty('--covered', `calc(var(--topbar-height) + ${height}px)`);
  return () => style.removeProperty('--covered');
}

/** Whether `el` stands over the page: then scrolling the page does nothing for it. @param {Element} el */
function isOverPage(el) {
  for (let up = el; up && up !== document.body; up = up.parentElement) if (getComputedStyle(up).position === 'fixed') return true;
  return false;
}

/**
 * What scrolls `el`, and from where to where on the screen that can be seen:
 * not what is under the bars, a footer or a keyboard.
 * @param {Element} el
 */
export function seenPart(el) {
  const root = document.scrollingElement ?? document.documentElement;
  const scroller = scrollerOf(el);
  const { offsetTop = 0, height = innerHeight } = globalThis.visualViewport ?? {};
  const end = offsetTop + height;
  if (scroller !== root) {
    const top = scroller.getBoundingClientRect().top + scroller.clientTop;
    return { scroller, first: Math.max(top, offsetTop), last: Math.min(top + scroller.clientHeight, end) };
  }
  if (isOverPage(el)) return { scroller: null, first: offsetTop, last: end };
  return { scroller: window, first: Math.max(parseFloat(getComputedStyle(document.documentElement).scrollPaddingTop) || 0, offsetTop), last: end };
}

/**
 * Scroll what `el` stands in until `box`, part of `el`, shows; its top comes first.
 * @param {Element} el @param {{ top: number, bottom: number }} box
 */
export function reveal(el, { top, bottom }) {
  const { scroller, first, last } = seenPart(el);
  const by = top < first ? top - first : Math.min(Math.max(0, bottom - last), top - first);
  if (Math.abs(by) >= 1) scroller?.scrollBy({ top: by, behavior: 'instant' });
}
