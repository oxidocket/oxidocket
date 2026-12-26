// SPDX-License-Identifier: MPL-2.0

// The caret stays in view: below the bars that stand over the page, and above
// a keyboard on the screen. A screen whose bars reach further down than the
// top bar says how far with `--covered` (styles/base.css): then the browser
// keeps clear of them by itself. The editor scrolls on its own, and asks here.
import { scrollerOf } from './keepPlace.js';

/** Say how far down (px) the bars of this screen reach below the top bar. Returns how to take it back. @param {number} height */
export function cover(height) {
  const { style } = document.documentElement;
  style.setProperty('--covered', `calc(var(--topbar-height) + ${height}px)`);
  return () => style.removeProperty('--covered');
}

/**
 * Scroll the page until `box`, part of `el`, shows; its top comes first.
 * @param {Element} el @param {{ top: number, bottom: number }} box
 */
export function reveal(el, { top, bottom }) {
  const root = document.scrollingElement ?? document.documentElement;
  if (scrollerOf(el) !== root) return;
  const { offsetTop = 0, height = innerHeight } = globalThis.visualViewport ?? {};
  const first = Math.max(parseFloat(getComputedStyle(document.documentElement).scrollPaddingTop) || 0, offsetTop);
  const last = offsetTop + height;
  const by = top < first ? top - first : Math.min(Math.max(0, bottom - last), top - first);
  if (Math.abs(by) >= 1) scrollBy({ top: by, behavior: 'instant' });
}
