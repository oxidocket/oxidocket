// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

import { TextSelection } from '@milkdown/prose/state';
import { afterEach, expect, it } from 'vitest';
import { mountRich } from './rich.js';
import { fakeLayout } from './testing.js';

let rich;
afterEach(() => {
  rich.destroy();
  document.body.replaceChildren();
});

const start = async (value) => {
  fakeLayout();
  const root = document.body.appendChild(document.createElement('div'));
  rich = await mountRich({ root, value, attributes: () => ({}), remoteImages: () => false, lookup: () => null, onkey: () => false, onselect: () => {}, onchange: () => {} });
  return root;
};
it.each([
  ['first', 'one', [-69, 11], -69],
  ['last', 'two', [280, 360], 60],
  ['whole one', 'two', [100, 180], 0],
  ['one that has no room', 'one', [-69, 400], 0],
])('brings the %s cell of the caret into view', async (_, text, [left, right], by) => {
  const root = await start('| a | b |\n|---|---|\n| one | two |');
  const box = root.querySelector('.tableWrapper');
  const cell = [...root.querySelectorAll('td')].find((c) => c.textContent === text);
  const rect = (l, r) => () => /** @type {any} */ ({ left: l, right: r, width: r - l, top: 0, bottom: 20, height: 20 });
  box.getBoundingClientRect = rect(0, 300);
  cell.getBoundingClientRect = rect(left, right);
  box.scrollLeft = 100;
  const { view } = rich;
  view.focus();
  const at = view.posAtDOM(cell.querySelector('p') ?? cell, 0);
  view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, at, at + 3)).scrollIntoView());
  expect(box.scrollLeft).toBe(100 + by);
});
it('a table scrolls in a box of its own, and stays a table', async () => {
  const root = await start('| a | b |\n|---|---|\n| 1 | 2 |');
  const table = root.querySelector('table');
  expect(table.parentElement.className).toBe('tableWrapper');
  expect([...table.rows].map((r) => r.cells.length)).toEqual([2, 2]);
  rich.focus('end');
  rich.insertText('x');
  expect(root.querySelector('table')).toBe(table);
  expect(rich.getMarkdown()).toContain('2x');
});
