// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { arrange, canvasSize, GAP, MAX_DRAWN, MAX_PIXELS, pageAt, pagesToDraw, placeAt, topOf, zoomBy, zoomStep } from './pageLayout.js';

const A4 = { width: 800, height: 1000 };
const slide = { width: 1600, height: 900 };

describe('arrange', () => {
  it('fits every page to the width, one under the other', () => {
    const layout = arrange([A4, slide], 3, 'width', 400);
    expect(layout.sizes).toEqual([{ width: 400, height: 500 }, { width: 400, height: 225 }, { width: 400, height: 500 }]);
    expect(layout.tops).toEqual([GAP, 500 + 2 * GAP, 725 + 3 * GAP]);
    expect([layout.width, layout.height]).toEqual([400, 1225 + 4 * GAP]);
  });

  it('does not blow a page up to the width of a large screen', () => {
    expect(arrange([A4], 1, 'width', 3000).width).toBe(1100);
  });

  it('draws at a scale, wider than the room if need be', () => {
    expect(arrange([A4, slide], 2, 2, 400)).toMatchObject({ width: 3200, scales: [2, 2] });
  });

  it('keeps absurd pages within what a browser can show', () => {
    expect(arrange([{ width: 10, height: 20_000 }], 1, 'width', 1000).height).toBeLessThanOrEqual(20_000 + 2 * GAP);
    const many = arrange([{ width: 100, height: 20_000 }], 1000, 4, 1000);
    expect(many.height).toBeLessThanOrEqual(16_000_000 + GAP);
    expect(arrange([{ width: 1e9, height: 1 }], 1, 4, 1000).width).toBeLessThanOrEqual(16_000_000);
  });
});

describe('the pages in view', () => {
  const layout = arrange([A4], 100, 1, 800);

  it('finds a page by its place', () => {
    expect([0, GAP, 1000, 1011 + GAP, 1012 + GAP, 1e9].map((y) => pageAt(layout, y))).toEqual([0, 0, 0, 0, 1, 99]);
  });

  it('draws one more on each side, and only pages there are', () => {
    expect(pagesToDraw(layout, 0, 500)).toEqual([0, 1]);
    expect(pagesToDraw(layout, 5 * 1012 + 100, 5 * 1012 + 600)).toEqual([4, 5, 6]);
    expect(pagesToDraw(layout, 1e6, 2e6)).toEqual([98, 99]);
  });

  it('never draws all of a thousand tiny pages', () => {
    const tiny = arrange([{ width: 10_000, height: 1 }], 1000, 'width', 500);
    expect(pagesToDraw(tiny, 0, 9000)).toHaveLength(MAX_DRAWN);
  });

  it('comes back to the same place when the pages have another size', () => {
    const place = placeAt(layout, 3 * 1012 + GAP + 250);
    expect(place).toEqual({ index: 3, part: 0.25 });
    expect(topOf(arrange([A4], 100, 2, 800), place)).toBe(3 * 2012 + GAP + 500);
  });
});

describe('zoom', () => {
  it('goes in steps and stops at the ends', () => {
    expect([zoomStep(0.87, 1), zoomStep(0.87, -1), zoomStep(1, 1), zoomStep(1, -1)]).toEqual([1, 0.75, 1.25, 0.75]);
    expect([zoomStep(4, 1), zoomStep(0.25, -1), zoomStep(0.1, -1), zoomStep(9, 1)]).toEqual([4, 0.25, 0.25, 4]);
    expect([zoomBy(1, 1.1), zoomBy(3.9, 2), zoomBy(0.3, 0.1)]).toEqual([1.1, 4, 0.25]);
  });
});

describe('canvasSize', () => {
  it('is as sharp as the screen', () => {
    expect(canvasSize({ width: 400.6, height: 500 }, 2, MAX_PIXELS.desktop)).toEqual({ ratio: 2, width: 801, height: 1000 });
  });

  it('gives up sharpness before memory', () => {
    // Safari on a phone ends a tab with canvases of more than 16 megapixels in all.
    expect(MAX_PIXELS).toEqual({ phone: 2048 * 2048, desktop: 4096 * 4096 });
    for (const page of [{ width: 5000, height: 5000 }, { width: 100_000, height: 20 }, { width: 3, height: 90_000 }]) {
      const { width, height, ratio } = canvasSize(page, 3, MAX_PIXELS.phone);
      expect(width * height).toBeLessThanOrEqual(MAX_PIXELS.phone);
      expect(Math.max(width, height)).toBeLessThanOrEqual(8192);
      expect(Math.min(width, height)).toBeGreaterThanOrEqual(1);
      expect(ratio).toBeLessThan(3);
    }
  });
});
