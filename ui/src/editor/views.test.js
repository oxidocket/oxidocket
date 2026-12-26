// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

import { TextSelection } from '@milkdown/prose/state';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
vi.mock('../files/fileViews.svelte.js', () => ({ showFile: vi.fn(() => ({ destroy: vi.fn() })) }));
import { showFile } from '../files/fileViews.svelte.js';
import { mountRich } from './rich.js';
import { fakeLayout } from './testing.js';

let rich;
afterEach(() => {
  rich.destroy();
  document.body.replaceChildren();
});

const start = async (value, files) => {
  fakeLayout();
  const root = document.body.appendChild(document.createElement('div'));
  rich = await mountRich({ root, value, files, attributes: () => ({}), remoteImages: () => false, lookup: () => null, onkey: () => false, onselect: () => {}, onchange: () => {} });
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

describe('the preview of a file', () => {
  const [HERE, SAVED] = ['0197f0a2-0000-4abc-8def-000000000001', '0197f0a2-0000-4abc-8def-000000000002'];
  const FILE = `::file[a.pdf]{ref=${HERE} view=preview}`;
  let tell;
  let upload;
  const files = { get: () => upload, now: (address) => address, watch: (listener) => ((tell = listener), () => {}), onalt: () => {} };
  const ids = () => showFile.mock.calls.map(([, { id, preview }]) => [id, preview]);
  beforeEach(() => {
    showFile.mockClear();
    upload = null;
  });

  it('is there for a file that the server has', async () => {
    const root = await start(FILE, files);
    expect(ids()).toEqual([[HERE, true]]);
    expect(showFile.mock.calls[0][0]).toBe(root.querySelector('.md-file'));
  });
  it('goes by the id that the file has since the page moved', async () => {
    await start(FILE, { ...files, now: (address) => address.replace(HERE, SAVED) });
    expect(ids()).toEqual([[SAVED, true]]);
  });
  it('comes when the upload has arrived, and goes when it starts over', async () => {
    upload = { id: HERE, state: 'running', progress: 0.5, isUnderWay: true };
    await start(FILE, files);
    expect(ids()).toEqual([]);
    Object.assign(upload, { state: 'done', attachment: { id: SAVED } });
    tell(upload);
    expect(ids()).toEqual([[SAVED, true]]);
    const [{ value: shown }] = showFile.mock.results;
    Object.assign(upload, { state: 'waiting', attachment: null });
    tell(upload);
    expect(shown.destroy).toHaveBeenCalledOnce();
    expect(ids()).toHaveLength(1);
  });
});
