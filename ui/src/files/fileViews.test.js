// SPDX-License-Identifier: MPL-2.0
// @vitest-environment jsdom
import { flushSync, tick } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

// PDF.js needs a real worker and canvas: the browser flows test it.
const doc = vi.hoisted(() => ({ open: null, opened: [] }));
vi.mock('./pdfDocument.js', () => ({
  MAX_PAGES: 1000,
  maxPixels: () => 2 ** 22,
  empty: () => {},
  openPdf: (url, opts) => {
    doc.opened.push({ url, ...opts });
    return doc.open(url, opts);
  },
}));
vi.mock('./preview.js', () => ({ followPreview: vi.fn() }));

import { api, ApiError } from '../lib/api.js';
import { renderMarkdown } from '../lib/markdown.js';
import { fileViews } from './fileViews.svelte.js';
import { followPreview } from './preview.js';
import { FileProblem } from './rangeFile.js';

const ID = '0197a1b2-0000-7000-8000-000000000001';
const CONTENT = `/api/v1/attachments/${ID}/content`;
const block = (label = 'report.pdf', view = 'preview') => `::file[${label}]{ref=${ID} view=${view}}`;
const pdf = { pageCount: 3, size: { width: 800, height: 1000 }, page: () => new Promise(() => {}), textOf: async () => ({ text: '', starts: [] }) };

let box;
let views;
let show;
const settle = async () => {
  await vi.dynamicImportSettled();
  for (let i = 0; i < 10; i++) await tick();
  flushSync();
};
const write = async (markdown) => {
  box.innerHTML = renderMarkdown(markdown);
  views.update(box);
  await settle();
};
const card = () => box.querySelector('.md-file > a');
const note = () => box.querySelector('.note').textContent.trim();

beforeEach(() => {
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} });
  vi.spyOn(api, 'get').mockResolvedValue({ size_bytes: 51_200 });
  followPreview.mockReset().mockImplementation((_, onchange) => {
    show = async (shown) => (onchange(shown), settle());
    return () => {};
  });
  doc.open = async () => pdf;
  doc.opened = [];
  box = document.body.appendChild(document.createElement('div'));
  views = fileViews();
});
afterEach(() => {
  views.destroy();
  box.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('files in a text', () => {
  it('adds the size to a card and asks for no preview', async () => {
    await write(block('a.zip', 'card'));
    expect(card().querySelector('.md-file-size').textContent).toBe('50 KB');
    expect(followPreview).not.toHaveBeenCalled();
    expect(note()).toBe('');
  });

  it('shows a PDF in place of its card', async () => {
    await write(block());
    expect(box.querySelector('.md-file').classList).toContain('md-shown');
    await show({ kind: 'ready', url: CONTENT });
    expect(doc.opened.map((d) => d.url)).toEqual([CONTENT]);
    expect(box.querySelector('[role=region]').getAttribute('aria-label')).toBe('Pages of report.pdf');
    expect(box.querySelector('.count').textContent).toBe('of 3');
  });

  it('keeps the card of an office file until its preview is there, and downloads the file itself', async () => {
    await write(block('plan.docx'));
    await show({ kind: 'busy', note: 'Preparing the preview…' });
    expect(note()).toBe('Preparing the preview…');
    expect(box.querySelector('.md-shown')).toBeNull();
    await show({ kind: 'ready', url: '/api/v1/attachments/x/preview/content', cut: true });
    expect(box.querySelector('.md-shown')).not.toBeNull();
    expect(box.querySelector('.download').getAttribute('href')).toBe(CONTENT);
    expect(box.querySelector('.cut').textContent).toContain('ends after 3 pages');
  });

  it.each(['password', 'damaged', 'browser', 'slow', 'offline', 'changed', 'refused', 'signedOut', 'maintenance', 'code'])('goes back to the card and says why: %s', async (reason) => {
    doc.open = async () => {
      throw new FileProblem(reason);
    };
    await write(block());
    await show({ kind: 'ready', url: CONTENT });
    expect(box.querySelector('.md-shown')).toBeNull();
    expect(note()).not.toBe('');
    expect(!!box.querySelector('.note button')).toBe(!['password', 'damaged', 'browser'].includes(reason));
    expect(card().getAttribute('href')).toBe(CONTENT);
  });

  it('opens again when asked to', async () => {
    await write(block());
    await show({ kind: 'ready', url: CONTENT });
    doc.opened[0].onproblem(new FileProblem('offline'));
    await settle();
    box.querySelector('.note button').click();
    await settle();
    await show({ kind: 'ready', url: CONTENT });
    expect(doc.opened).toHaveLength(2);
    expect(box.querySelector('[role=region]')).not.toBeNull();
  });

  it('takes the link away from a file that is gone, also when it goes while open', async () => {
    api.get.mockRejectedValue(new ApiError(404, {}));
    await write(block('a.zip', 'card'));
    expect(card().hasAttribute('href')).toBe(false);
    api.get.mockResolvedValue({ size_bytes: 1 });
    await write(block());
    await show({ kind: 'ready', url: CONTENT });
    doc.opened[0].onproblem(new FileProblem('gone'));
    await settle();
    expect(card().hasAttribute('href')).toBe(false);
    expect(note()).toContain('deleted');
  });

  it('does not leave the page with Backspace, which some browsers do outside of a field', async () => {
    await write(block());
    await show({ kind: 'ready', url: CONTENT });
    const e = new KeyboardEvent('keydown', { key: 'Backspace', bubbles: true, cancelable: true });
    box.querySelector('[role=region]').dispatchEvent(e);
    expect(e.defaultPrevented).toBe(true);
  });

  it('keeps an open document when the text is drawn again, and closes it with its block', async () => {
    await write(block());
    await show({ kind: 'ready', url: CONTENT });
    const viewer = box.querySelector('.viewer');
    await write(`New words\n\n${block()}`);
    expect(box.querySelector('.viewer')).toBe(viewer);
    expect(box.querySelector('.md-shown')).not.toBeNull();
    expect(card().querySelector('.md-file-size').textContent).toBe('50 KB');
    expect(doc.opened).toHaveLength(1);
    await write('Only words');
    expect(doc.opened[0].signal.aborted).toBe(true);
  });
});
