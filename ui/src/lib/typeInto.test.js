// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { beforeEach, expect, it, vi } from 'vitest';
import { typeChanges, typeInto } from './typeInto.js';

let area;
let other;
/** What the browser was asked to do: only that can be undone. */
let typed;
beforeEach(() => {
  document.body.innerHTML = '<textarea></textarea><button></button>';
  [area, other] = /** @type {any} */ (document.body.children);
  typed = [];
  document.execCommand = vi.fn((command, _, text) => {
    typed.push([command, area.value.slice(area.selectionStart, area.selectionEnd), text]);
    area.setRangeText(text, area.selectionStart, area.selectionEnd, 'end');
    area.dispatchEvent(new Event('input', { bubbles: true }));
    return true;
  });
});

it('puts a text in place of another as the browser does for typing, once', () => {
  const heard = vi.fn();
  area.value = 'Ask @ad now';
  area.addEventListener('input', heard);
  typeInto(area, '@ada', 4, 7);
  expect(typed).toEqual([['insertText', '@ad', '@ada']]);
  expect([area.value, area.selectionStart, area.selectionEnd]).toEqual(['Ask @ada now', 8, 8]);
  expect(heard).toHaveBeenCalledOnce();
});
it('takes a text out, and does nothing for nothing', () => {
  area.value = 'one two';
  typeInto(area, '', 3, 7);
  typeInto(area, '', 1, 1);
  expect(typed).toEqual([['delete', ' two', '']]);
  expect(area.value).toBe('one');
});
it('works where the browser cannot do that, and says so', () => {
  /** @type {any} */ (document).execCommand = undefined;
  const heard = vi.fn();
  area.value = 'one two';
  area.addEventListener('input', heard);
  typeInto(area, 'three', 4, 7);
  expect([area.value, area.selectionStart]).toEqual(['one three', 9]);
  expect(heard).toHaveBeenCalledOnce();
});
it('leaves the focus where it is', () => {
  other.focus();
  typeInto(area, 'x');
  expect(document.activeElement).toBe(other);
  area.focus();
  typeInto(area, 'y');
  expect(document.activeElement).toBe(area);
});
it.each([
  ['one two three', 'one 2 three', 'two', '2'],
  ['aa', 'aaa', '', 'a'],
  ['aaa', 'aa', 'a', ''],
  ['', 'new', '', 'new'],
  // These share half of their code units with their neighbors.
  ['a😀b', 'a😁b', '😀', '😁'],
  ['a𐀀b', 'a𐐀b', '𐀀', '𐐀'],
  ['😀', '😀😁', '', '😁'],
  ['😁😀', '😀', '😁', ''],
])('changes only what differs: %j to %j', (from, to, out, put) => {
  area.value = from;
  typeChanges(area, to);
  expect(area.value).toBe(to);
  expect(typed.map(([, was, is]) => [was, is ?? ''])).toEqual([[out, put]]);
});
