// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { holdPlace, keepPlace } from './keepPlace.js';

let root;
let heights;
let scrollTop;
const scrollBy = vi.fn(({ top }) => (scrollTop += top));
beforeEach(() => {
  document.body.innerHTML = '<div id="t"><p></p><p></p><p></p></div>';
  root = document.getElementById('t');
  heights = [100, 100, 100];
  const page = document.documentElement;
  Object.defineProperty(document, 'scrollingElement', { value: page, configurable: true });
  Object.defineProperty(page, 'scrollTop', { get: () => scrollTop, configurable: true });
  page.scrollBy = scrollBy;
  const rect = (from, to) => () => ({ top: 50 + from() - scrollTop, bottom: 50 + to() - scrollTop });
  const sum = (n) => heights.slice(0, n).reduce((a, b) => a + b, 0);
  [...root.children].forEach((p, i) => (p.getBoundingClientRect = /** @type {any} */ (rect(() => sum(i), () => sum(i + 1)))));
  root.getBoundingClientRect = /** @type {any} */ (rect(() => 0, () => sum(3)));
});
afterEach(() => vi.clearAllMocks());

it.each([
  ['above the line you read', 200, 0, 20],
  ['below it', 200, 2, 0],
  ['while you see its top', 0, 0, 0],
  ['when you are past all of it', 500, 1, 20],
])('a change %s', (_, at, which, moves) => {
  scrollTop = at;
  keepPlace(root, () => (heights[which] += 20));
  expect(scrollTop).toBe(at + moves);
});

it.each([
  ['stays at its height on the screen', 300, 850, 1000, 1550],
  ['is left where it is, if you had scrolled away', -80, 470, 550, 1000],
])('what you write in, replaced: %s', (_, before, after, jumped, then) => {
  const [panel, field] = [document.createElement('div'), document.createElement('p')];
  document.body.append(panel);
  panel.append(field);
  panel.style.overflowY = 'auto';
  Object.defineProperties(panel, { scrollHeight: { value: 5000 }, clientHeight: { value: 500 } });
  panel.scrollBy = /** @type {any} */ (({ top }) => (panel.scrollTop += top));
  panel.scrollTop = 1000;
  let top = before;
  const back = holdPlace(field, () => top);
  top = after;
  panel.scrollTop = jumped;
  back();
  expect(panel.scrollTop).toBe(then);
});
