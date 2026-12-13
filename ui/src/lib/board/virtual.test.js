// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { slotAt, slotFromCenters, useVirtual, visibleRows } from './virtual.js';

describe('naturally sized lists', () => {
  it('drops before the first card whose middle is below the pointer', () => {
    const centers = [40, 130, 260];
    expect(slotFromCenters(centers, 10)).toBe(0);
    expect(slotFromCenters(centers, 100)).toBe(1);
    expect(slotFromCenters(centers, 200)).toBe(2);
    expect(slotFromCenters(centers, 999)).toBe(3);
    expect(slotFromCenters([], 50)).toBe(0);
  });

  it('virtualizes only long columns', () => {
    expect(useVirtual(50)).toBe(false);
    expect(useVirtual(51)).toBe(true);
  });
});

describe('slotAt', () => {
  it('maps a pointer position to a drop slot, stable while over the open slot', () => {
    const at = (y, scrollTop = 0) => slotAt({ y, top: 100, scrollTop, rowHeight: 50, count: 4 });
    expect(at(90)).toBe(0);
    expect(at(149)).toBe(0);
    expect(at(150)).toBe(1);
    expect(at(320, 0)).toBe(4);
    expect(at(900)).toBe(4);
    expect(at(110, 100)).toBe(2);
  });
});

describe('visibleRows', () => {
  const base = { rowHeight: 100, count: 1000, overscan: 2 };

  it('renders only the rows in view, plus overscan', () => {
    const r = visibleRows({ ...base, scrollTop: 0, viewport: 350 });
    expect(r.indices).toEqual([0, 1, 2, 3, 4, 5]);
    expect(r.height).toBe(100_000);
  });

  it('follows the scroll position', () => {
    const r = visibleRows({ ...base, scrollTop: 50_000, viewport: 300 });
    expect(r.indices[0]).toBe(498);
    expect(r.indices.at(-1)).toBe(504);
  });

  it('keeps pinned rows mounted (the focused or dragged card) even off screen', () => {
    const r = visibleRows({ ...base, scrollTop: 0, viewport: 300, pinned: [900, 2, -1, 5000] });
    expect(r.indices).toEqual([0, 1, 2, 3, 4, 900]);
  });

  it('copes with empty lists and a viewport that is not measured yet', () => {
    expect(visibleRows({ ...base, count: 0, scrollTop: 0, viewport: 300 }).indices).toEqual([]);
    expect(visibleRows({ ...base, count: 50, scrollTop: 0, viewport: 0 }).indices.length).toBeGreaterThan(0);
  });
});
