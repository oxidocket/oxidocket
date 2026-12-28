// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

import { TextSelection } from '@milkdown/prose/state';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
vi.mock('../files/fileViews.svelte.js', () => ({ showFile: vi.fn(() => ({ destroy: vi.fn() })) }));
import { fakeLayout } from './testing.js';
vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn() } }));

const { api } = await import('../lib/api.js');
const { forgetPerson } = await import('../lib/forget.js');
const { fileLost, noteFiles } = await import('../state/references.svelte.js');
const { showFile } = await import('../files/fileViews.svelte.js');
const { mountRich } = await import('./rich.js');

let rich;
afterEach(() => {
  rich.destroy();
  document.body.replaceChildren();
  forgetPerson();
  vi.clearAllMocks();
});

const start = async (value, files) => {
  fakeLayout();
  const root = document.body.appendChild(document.createElement('div'));
  rich = await mountRich({ root, value, attributes: () => ({}), remoteImages: () => false, files, lookup: () => null, onkey: () => false, onselect: () => {}, onchange: () => {} });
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
  it('goes with the file, and comes back with it', async () => {
    const root = await start(FILE, { ...files, now: (address) => address.replace(HERE, SAVED) });
    const settle = () => new Promise((done) => setTimeout(done, 80));
    fileLost(SAVED);
    await settle();
    expect(showFile.mock.results[0].value.destroy).toHaveBeenCalledOnce();
    expect(root.querySelector('.md-file').textContent.match(/Not available/g)).toHaveLength(1);
    noteFiles({ attachments: [{ id: SAVED, available: true }] });
    await settle();
    expect(ids()).toEqual([[SAVED, true], [SAVED, true]]);
  });
});

describe('a file that is not there', () => {
  const [HERE, GONE] = ['0197f0a2-1111-4abc-8def-0123456789ab', '0197f0a2-2222-4abc-8def-0123456789ab'];
  const url = (id) => `/api/v1/attachments/${id}/content`;
  const TEXT = `::file[plan.pdf]{ref=${HERE}}\n\n::file[salary.pdf]{ref=${GONE}}\n\n![sketch](${url(GONE)}) ![okay](${url(HERE)})\n\n:::figure{align=center width=50}\n![plan](${url(GONE)})\nThe caption\n:::`;
  const settle = (ms = 80) => new Promise((done) => setTimeout(done, ms));
  const cards = (root) => [...root.querySelectorAll('.md-file-card')].map((c) => [...c.children].map((n) => n.textContent));
  const chips = (root) => [...root.querySelectorAll('.image-chip')].map((c) => c.textContent);
  beforeEach(() => {
    noteFiles({ attachments: [{ id: HERE, available: true }, { id: GONE, available: false }] });
  });

  it('is told in the words of the reading view, without a question, and the text stays', async () => {
    const root = await start(TEXT);
    await settle();
    expect(cards(root)).toEqual([['PDF', 'plan.pdf'], ['PDF', 'salary.pdf', 'Not available']]);
    expect(chips(root)).toEqual(['Image: sketch (not available)', 'Image: plan (not available)']);
    expect(root.querySelector('figcaption').textContent).toBe('The caption');
    expect(api.get).not.toHaveBeenCalled();
    expect(rich.getMarkdown().trim()).toBe(TEXT);
    noteFiles({ attachments: [{ id: GONE, available: true }] });
    await settle();
    expect(cards(root)[1]).toEqual(['PDF', 'salary.pdf']);
    expect(chips(root)).toEqual([]);
  });
  it('is there while this tab uploads it', async () => {
    const upload = { id: GONE, state: 'running', progress: 0.5, isUnderWay: true, file: {}, preview: '' };
    const root = await start(`::file[salary.pdf]{ref=${GONE}}`, { get: () => upload, now: (a) => a, watch: () => () => {}, onalt: () => {} });
    fileLost(GONE);
    await settle();
    expect(root.querySelector('.md-file-card').textContent).not.toContain('Not available');
  });
});
