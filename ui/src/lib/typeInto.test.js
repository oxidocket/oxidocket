// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { beforeEach, expect, it, vi } from 'vitest';
import { difference, movedBy, succeed, typeChanges, typeInto } from './typeInto.js';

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
it('never writes into another field when this one cannot take the focus', () => {
  const next = document.body.appendChild(document.createElement('textarea'));
  next.value = 'other';
  next.focus();
  area.value = 'mine';
  area.disabled = true;
  expect(typeInto(area, 'new', 0, 4)).toBe(false);
  expect([area.value, next.value]).toEqual(['new', 'other']);
  expect(typed).toEqual([]);
  expect(document.activeElement).toBe(next);
});
it('sets a text of very many lines at once: the browser would take minutes', () => {
  area.value = 'a b';
  expect(typeInto(area, '\n'.repeat(5000), 1, 2)).toBe(false);
  expect(typed).toEqual([]);
  expect(area.value).toBe(`a${'\n'.repeat(5000)}b`);
  expect(typeInto(area, 'c')).toBe(true);
});
it.each([
  ['before what changed', 'one two three', 'one 2 three', 2, 2],
  ['after it', 'one two three', 'one 2 three', 10, 8],
  ['in it', 'one two three', 'one 2 three', 6, 5],
  ['in what was written on', 'secret more', 'more', 9, 2],
  ['in a text that stays', 'same', 'same', 3, 3],
])('knows where a caret goes %s', (_, now, next, from, to) => expect(movedBy(difference(now, next), from)).toBe(to));
it('a field in the place of another has its text, caret, focus and height, and forgets the rest', () => {
  area.value = 'secret more';
  area.style.height = '90px';
  area.focus();
  area.setSelectionRange(9, 11);
  area.scrollTop = 40;
  const take = succeed(area, 'more');
  const next = document.createElement('textarea');
  area.replaceWith(next);
  take(next);
  expect([next.value, next.selectionStart, next.selectionEnd, next.style.height, next.scrollTop]).toEqual(['more', 2, 4, '90px', 40]);
  expect(document.activeElement).toBe(next);
  other.focus();
  const later = document.body.appendChild(document.createElement('textarea'));
  succeed(next, 'x')(later);
  expect(later.value).toBe('x');
  expect(document.activeElement).toBe(other);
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
