// SPDX-License-Identifier: MPL-2.0

import { expect, it } from 'vitest';
import { createPlaces } from './openDocuments.js';

const holder = (seen) => ({ isSeen: seen, left: 0, seen() { return this.isSeen; }, leave() { this.left++; } });

it('makes room with the document that is out of view, the longest open first', () => {
  const places = createPlaces(() => 2);
  const [a, b, c, d] = [holder(false), holder(false), holder(true), holder(true)];
  expect([a, b, b, c].map((h) => places.take(h))).toEqual([true, true, true, true]);
  expect([a.left, b.left]).toEqual([1, 0]);
  expect(places.take(d)).toBe(true);
  expect(b.left).toBe(1);
});

it('closes none that someone sees, unless the reader asks for it', () => {
  const places = createPlaces(() => 1);
  const [a, b] = [holder(true), holder(true)];
  places.take(a);
  expect(places.take(b)).toBe(false);
  expect(a.left).toBe(0);
  expect(places.take(b, true)).toBe(true);
  expect(a.left).toBe(1);
  places.give(b);
  expect(places.take(a)).toBe(true);
});
