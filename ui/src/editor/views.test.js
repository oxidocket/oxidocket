// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

import { afterEach, expect, it } from 'vitest';
import { mountRich } from './rich.js';
import { fakeLayout } from './testing.js';

let rich;
afterEach(() => {
  rich.destroy();
  document.body.replaceChildren();
});

it('a table scrolls in a box of its own, and stays a table', async () => {
  fakeLayout();
  const value = '| a | b |\n|---|---|\n| 1 | 2 |';
  const root = document.body.appendChild(document.createElement('div'));
  rich = await mountRich({ root, value, attributes: () => ({}), remoteImages: () => false, lookup: () => null, onkey: () => false, onselect: () => {}, onchange: () => {} });
  const table = root.querySelector('table');
  expect(table.parentElement.className).toBe('tableWrapper');
  expect([...table.rows].map((r) => r.cells.length)).toEqual([2, 2]);
  rich.focus('end');
  rich.insertText('x');
  expect(root.querySelector('table')).toBe(table);
  expect(rich.getMarkdown()).toContain('2x');
});
