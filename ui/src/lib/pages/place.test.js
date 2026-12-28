// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { beforeEach, expect, it, vi } from 'vitest';
import { goToPlace, placeIn } from './place.js';

let y;
/** A text of blocks 200px high, `above` px below the top of the document. */
function text(count, above) {
  const root = document.createElement('div');
  for (let i = 0; i < count; i++) {
    const p = document.createElement('p');
    p.getBoundingClientRect = () => new DOMRect(0, above + i * 200 - y, 100, 200);
    root.append(p);
  }
  return root;
}
beforeEach(() => {
  y = 0;
  globalThis.DOMRect ??= class { constructor(x, top) { this.top = top; } };
  globalThis.scrollBy = vi.fn(({ top }) => (y += top));
});

it('has no place at the beginning: the title is in view', () => {
  expect(placeIn(text(10, 300))).toBeNull();
  expect(placeIn(null)).toBeNull();
});
it('shows the same paragraph at the same height in another view', () => {
  y = 1430;
  const place = placeIn(text(10, 300));
  expect(place).toMatchObject({ index: 6, of: 10 });
  y = 0;
  const editor = text(10, 340);
  expect(goToPlace(editor, place)).toBe(editor.children[6]);
  expect(editor.children[6].getBoundingClientRect().top).toBe(place.y);
});
it('goes about as far when the blocks differ', () => {
  const other = text(20, 300);
  expect(goToPlace(other, { index: 5, of: 10, y: 0 })).toBe(other.children[10]);
  expect(goToPlace(text(0, 0), { index: 5, of: 10, y: 0 })).toBeNull();
});
