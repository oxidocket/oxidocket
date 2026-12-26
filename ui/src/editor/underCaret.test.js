// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, expect, it, vi } from 'vitest';
import { expectLinear } from '../lib/testing.js';
import { caretIn, underCaret } from './underCaret.js';

afterEach(() => (vi.restoreAllMocks(), (document.body.innerHTML = '')));

it('stands under the caret, and inside its box on both sides', () => {
  expect(underCaret({ left: 150, bottom: 90 }, /** @type {any} */ ({ left: 50, top: 20 }), 240)).toBe('left: max(8px, min(100px, 100% - 248px)); top: 76px');
});

/** A field from 100 to 200 on the screen, whose caret stands `y` below the start of its text. */
function caretAt(y, scrolled = 0) {
  const area = document.body.appendChild(document.createElement('textarea'));
  area.value = 'one @ad and more';
  area.setSelectionRange(6, 6);
  area.scrollTop = scrolled;
  area.getBoundingClientRect = () => /** @type {any} */ ({ left: 10, top: 100, bottom: 200 });
  let set = '';
  for (const [name, value] of Object.entries({ offsetLeft: 30, offsetTop: y, offsetHeight: 20 }))
    vi.spyOn(HTMLElement.prototype, /** @type {any} */ (name), 'get').mockImplementation(function () {
      set = this.parentElement?.textContent ?? '';
      return value;
    });
  return { ...caretIn(area), set };
}
it.each([
  ['in the field', 40, 0, { left: 40, top: 140, bottom: 160 }],
  ['in a field that is scrolled', 340, 300, { left: 40, top: 140, bottom: 160 }],
  ['above what the field shows', 40, 300, { left: 40, top: 100, bottom: 100 }],
  ['below it', 340, 0, { left: 40, top: 200, bottom: 200 }],
])('finds the caret %s', (_, y, scrolled, at) => {
  const { set, ...found } = caretAt(y, scrolled);
  expect(found).toEqual(at);
  expect(set).toBe('one @ad');
  expect(document.body.children).toHaveLength(1);
});
it('takes time in proportion to the length of the text', async () => {
  const field = (n) => {
    const area = document.body.appendChild(document.createElement('textarea'));
    area.value = 'some words @ad\n'.repeat(n);
    area.setSelectionRange(area.value.length, area.value.length);
    return area;
  };
  await expectLinear(field, caretIn, 2000);
});
it('sets the text in the type of the field, also where `font` is empty', () => {
  const area = document.body.appendChild(document.createElement('textarea'));
  area.style.cssText = 'font-family: monospace; font-size: 13px; letter-spacing: 1px';
  const add = vi.spyOn(document.body, 'append');
  caretIn(area);
  const { style } = /** @type {HTMLElement} */ (add.mock.calls[0][0]);
  expect([style.fontFamily, style.fontSize, style.letterSpacing]).toEqual(['monospace', '13px', '1px']);
});
