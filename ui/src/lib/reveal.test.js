// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { cover, reveal } from './reveal.js';

const html = document.documentElement;
beforeEach(() => {
  document.body.innerHTML = '<div id="panel"><p></p></div>';
  vi.stubGlobal('scrollBy', vi.fn());
  vi.stubGlobal('innerHeight', 800);
  html.style.scrollPaddingTop = '150px';
});
afterEach(() => (vi.unstubAllGlobals(), html.removeAttribute('style')));

const scrolled = (box) => (reveal(document.querySelector('p'), box), /** @type {any} */ (scrollBy).mock.calls.map(([to]) => to.top));

it('says how far down the bars reach, and takes it back', () => {
  const uncover = cover(100);
  expect(html.style.getPropertyValue('--covered')).toBe('calc(var(--topbar-height) + 100px)');
  uncover();
  expect(html.style.getPropertyValue('--covered')).toBe('');
});
it.each([
  ['in view', { top: 150, bottom: 170 }, []],
  ['under the bars', { top: 120, bottom: 140 }, [-30]],
  ['below the screen', { top: 790, bottom: 810 }, [10]],
  ['higher than the screen: its top', { top: 200, bottom: 1500 }, [50]],
])('scrolls what is %s', (_, box, by) => expect(scrolled(box)).toEqual(by));
it('keeps clear of a keyboard on the screen, and of what is pushed out above it', () => {
  vi.stubGlobal('visualViewport', { offsetTop: 200, height: 300 });
  expect(scrolled({ top: 480, bottom: 520 })).toEqual([20]);
  expect(scrolled({ top: 180, bottom: 210 })).toEqual([20, -20]);
});
it('leaves the page alone for what scrolls in a panel of its own', () => {
  const panel = document.getElementById('panel');
  panel.style.overflowY = 'auto';
  Object.defineProperty(panel, 'scrollHeight', { value: 500 });
  Object.defineProperty(panel, 'clientHeight', { value: 100 });
  expect(scrolled({ top: 0, bottom: 20 })).toEqual([]);
});
