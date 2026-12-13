// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { place } from './position.js';

const viewport = { width: 1000, height: 800 };
const anchor = { top: 100, bottom: 130, left: 200, right: 300, width: 100, height: 30 };
const float = { width: 160, height: 120 };

describe('place', () => {
  it('places below-start with a gap', () => {
    expect(place(anchor, float, 'bottom-start', viewport)).toEqual({ top: 136, left: 200, placement: 'bottom-start' });
  });
  it('aligns to the end', () => {
    expect(place(anchor, float, 'bottom-end', viewport).left).toBe(140);
  });
  it('centres for top placement when it fits', () => {
    const roomy = { ...anchor, top: 400, bottom: 430 };
    expect(place(roomy, float, 'top', viewport)).toEqual({ top: 400 - 6 - 120, left: 170, placement: 'top' });
  });
  it('flips top to bottom near the top edge', () => {
    expect(place(anchor, float, 'top', viewport)).toEqual({ top: 136, left: 170, placement: 'bottom' });
  });
  it('flips to the other side when there is no room', () => {
    const low = { ...anchor, top: 700, bottom: 730 };
    const r = place(low, float, 'bottom-start', viewport);
    expect(r.placement).toBe('top-start');
    expect(r.top).toBe(700 - 6 - 120);
  });
  it('places to the right, vertically centred', () => {
    expect(place(anchor, float, 'right', viewport)).toEqual({ top: 55, left: 306, placement: 'right' });
  });
  it('flips right to left when there is no room', () => {
    const edge = { ...anchor, left: 900, right: 950 };
    expect(place(edge, float, 'right', viewport)).toEqual({ top: 55, left: 900 - 6 - 160, placement: 'left' });
  });
  it('clamps inside the viewport horizontally', () => {
    const right = { ...anchor, left: 950, right: 990 };
    expect(place(right, float, 'bottom-start', viewport).left).toBe(1000 - 8 - 160);
    const left = { ...anchor, left: 0, right: 20 };
    expect(place(left, float, 'bottom-end', viewport).left).toBe(8);
  });
});
