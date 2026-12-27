// SPDX-License-Identifier: MPL-2.0

import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { createScrollMemory } from './scrollMemory.js';

let win;
/** The document gets this high; a browser keeps the position inside it. */
const height = (h) => {
  win.document.documentElement.scrollHeight = h;
  if (win.scrollY > h - win.innerHeight) win.scrollTo(0, h);
};
let memory;
const stored = new Map();
beforeEach(() => {
  vi.useFakeTimers();
  stored.clear();
  const on = {};
  win = {
    scrollY: 0,
    innerHeight: 800,
    document: { documentElement: { scrollHeight: 5000 } },
    sessionStorage: { getItem: (k) => stored.get(k) ?? null, setItem: (k, v) => stored.set(k, v) },
    requestAnimationFrame: (f) => setTimeout(f, 16),
    cancelAnimationFrame: clearTimeout,
    addEventListener: (t, f) => (on[t] ??= new Set()).add(f),
    removeEventListener: (t, f) => on[t]?.delete(f),
    fire: (t) => [...(on[t] ?? [])].forEach((f) => f({})),
    scrollTo: (to, y = to.top) => {
      win.scrollY = Math.max(0, Math.min(y, win.document.documentElement.scrollHeight - win.innerHeight));
      win.fire('scroll');
    },
  };
  memory = createScrollMemory(win);
  memory.start();
});
afterEach(() => vi.useRealTimers());

it('returns to where you were, once the screen is long enough again', () => {
  memory.arrive('a');
  win.scrollTo(0, 2500);
  memory.arrive('b');
  win.scrollTo(0, 0);
  // Back: the page is still loading.
  height(900);
  expect(memory.arrive('a', { back: true })).toBe(true);
  vi.advanceTimersByTime(1500);
  expect(win.scrollY).toBeLessThan(200);
  expect(memory.holding()).toBe(true);
  height(5000);
  vi.advanceTimersByTime(100);
  expect(win.scrollY).toBe(2500);
  memory.ready();
  vi.advanceTimersByTime(2000);
  expect(memory.holding()).toBe(false);
});
it('holds the place while the screen before still stands there, and then the right one comes', () => {
  memory.arrive('a');
  win.scrollTo(0, 2500);
  memory.arrive('b');
  // The other screen is long, too, so the place seems to be reached at once.
  memory.arrive('a', { back: true });
  vi.advanceTimersByTime(700);
  height(900);
  vi.advanceTimersByTime(700);
  height(5000);
  vi.advanceTimersByTime(100);
  expect(win.scrollY).toBe(2500);
});
it('holds it also when the screen in between came and went before anyone could look', () => {
  memory.arrive('a');
  win.scrollTo(0, 2500);
  memory.arrive('b');
  memory.arrive('a', { back: true });
  vi.advanceTimersByTime(100);
  height(900);
  height(4900);
  vi.advanceTimersByTime(100);
  expect(win.scrollY).toBe(2500);
});
it('holds it while pictures move the text, but not for ever', () => {
  memory.arrive('a');
  win.scrollTo(0, 2500);
  memory.arrive('b');
  memory.arrive('a', { back: true });
  memory.ready();
  height(2000);
  vi.advanceTimersByTime(100);
  height(5000);
  vi.advanceTimersByTime(100);
  expect(win.scrollY).toBe(2500);
  vi.advanceTimersByTime(2000);
  win.scrollTo(0, 700);
  vi.advanceTimersByTime(2000);
  expect(win.scrollY).toBe(700);
});
it('never jumps late, when the screen did not say it was ready', () => {
  memory.arrive('a');
  win.scrollTo(0, 2500);
  memory.arrive('b');
  height(900);
  memory.arrive('a', { back: true });
  vi.advanceTimersByTime(20_000);
  height(5000);
  vi.advanceTimersByTime(20_000);
  expect(win.scrollY).toBeLessThan(200);
});
it('is not misled by the scrolling that a short, loading screen causes', () => {
  memory.arrive('a');
  win.scrollTo(0, 2500);
  memory.arrive('b');
  height(900);
  memory.arrive('a', { back: true });
  win.scrollTo(0, 0);
  memory.arrive('b', { back: true });
  height(5000);
  memory.arrive('a', { back: true });
  vi.advanceTimersByTime(1000);
  expect(win.scrollY).toBe(2500);
});
it('returns to the very end, where Firefox says a part of a pixel more than there is', () => {
  memory.arrive('a');
  win.scrollY = 4200.3;
  win.fire('scroll');
  memory.arrive('b');
  win.scrollTo(0, 0);
  memory.arrive('a', { back: true });
  vi.advanceTimersByTime(100);
  expect(win.scrollY).toBe(4200);
});
it('starts a new screen without a place', () => {
  memory.arrive('a');
  win.scrollTo(0, 2500);
  memory.arrive('b');
  expect(memory.holding()).toBe(false);
});
it.each(['wheel', 'touchstart', 'keydown', 'pointerdown'])('gives way to the reader (%s)', (input) => {
  memory.arrive('a');
  win.scrollTo(0, 2500);
  memory.arrive('b');
  height(900);
  memory.arrive('a', { back: true });
  vi.advanceTimersByTime(100);
  win.fire(input);
  height(5000);
  vi.advanceTimersByTime(1000);
  expect(win.scrollY).toBeLessThan(200);
});
it('gives way to a scroll bar, which sends no input', () => {
  memory.arrive('a');
  win.scrollTo(0, 2500);
  memory.arrive('b');
  memory.arrive('a', { back: true });
  vi.advanceTimersByTime(100);
  win.scrollTo(0, 2600);
  vi.advanceTimersByTime(1000);
  expect(win.scrollY).toBe(2600);
});
it('goes as far as it can when the text became shorter', () => {
  memory.arrive('a');
  win.scrollTo(0, 2500);
  memory.arrive('b');
  height(2000);
  memory.arrive('a', { back: true });
  memory.ready();
  vi.advanceTimersByTime(50);
  expect(win.scrollY).toBe(1200);
  vi.advanceTimersByTime(2000);
  expect(memory.holding()).toBe(false);
});
it('survives a reload', () => {
  memory.arrive('a');
  win.scrollTo(0, 2500);
  win.fire('pagehide');
  win.scrollY = 0;
  memory = createScrollMemory(win);
  memory.arrive('a', { back: true });
  vi.advanceTimersByTime(1000);
  expect(win.scrollY).toBe(2500);
});
