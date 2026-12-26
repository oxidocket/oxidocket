// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cover, reveal, seenPart } from './reveal.js';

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
describe('in a dialog', () => {
  let panel;
  let moved;
  beforeEach(() => {
    panel = document.getElementById('panel');
    panel.style.overflowY = 'auto';
    panel.getBoundingClientRect = () => /** @type {any} */ ({ top: 100, bottom: 400 });
    moved = [];
    panel.scrollBy = ({ top }) => moved.push(top);
    for (const [name, value] of Object.entries({ scrollHeight: 500, clientHeight: 300, clientTop: 0 })) Object.defineProperty(panel, name, { value, configurable: true });
  });
  it.each([
    ['in view', { top: 100, bottom: 120 }, []],
    ['behind its footer', { top: 380, bottom: 450 }, [50]],
    ['under its header', { top: 90, bottom: 110 }, [-10]],
    ['higher than it: its top', { top: 200, bottom: 900 }, [100]],
  ])('scrolls what is %s, and leaves the page alone', (_, box, by) => {
    expect(scrolled(box)).toEqual([]);
    expect(moved).toEqual(by);
  });
  it('minds a keyboard over it', () => {
    vi.stubGlobal('visualViewport', { offsetTop: 0, height: 300 });
    scrolled({ top: 280, bottom: 320 });
    expect(moved).toEqual([20]);
  });
  it('leaves the page behind it alone when there is nothing to scroll', () => {
    panel.style.overflowY = '';
    panel.style.position = 'fixed';
    expect(scrolled({ top: 0, bottom: 900 })).toEqual([]);
    expect(moved).toEqual([]);
  });
  it('says how much of it can be seen', () => expect(seenPart(document.querySelector('p'))).toMatchObject({ first: 100, last: 400 }));
});
