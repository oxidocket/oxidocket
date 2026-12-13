// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { offCentre } from './scroll.js';

describe('keeping a jumped-to element in view', () => {
  it('asks to re-centre when the element drifted out of the middle of the viewport', () => {
    // 900px viewport: the middle band is roughly 225-675.
    expect(offCentre({ top: 400, bottom: 480 }, 900)).toBe(false);
    expect(offCentre({ top: 856, bottom: 936 }, 900)).toBe(true);
    expect(offCentre({ top: -40, bottom: 40 }, 900)).toBe(true);
  });
  it('lets a tall element start near the top', () => {
    expect(offCentre({ top: 120, bottom: 1400 }, 900)).toBe(false);
  });
});
