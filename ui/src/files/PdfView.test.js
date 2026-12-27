// SPDX-License-Identifier: MPL-2.0
// @vitest-environment jsdom
import { flushSync, mount, tick, unmount } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

vi.mock('./pdfDocument.js', () => ({ MAX_PAGES: 1000, maxPixels: () => 2 ** 22, empty: vi.fn() }));
import { empty } from './pdfDocument.js';
import PdfView from './PdfView.svelte';

const SIZE = { width: 800, height: 1000 };
let doc;
let app;
let box;
let resized;
const settle = async (ms = 0) => {
  await vi.advanceTimersByTimeAsync(ms);
  await tick();
  flushSync();
};
const show = async (props = {}) => {
  app = mount(PdfView, { target: box, props: { doc, label: 'a.pdf', href: '/a', ontoggle() {}, ...props } });
  flushSync();
  resized();
  await settle(1);
  await settle(1);
};
const button = (label) => box.querySelector(`button[aria-label="${label}"]`);

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal('ResizeObserver', class { constructor(f) { resized = f; } observe() {} disconnect() {} });
  for (const [name, size] of [['clientWidth', 600], ['clientHeight', 700]]) vi.spyOn(HTMLElement.prototype, name, 'get').mockReturnValue(size);
  const page = {
    size: SIZE,
    unit: 1,
    draw: vi.fn(async () => ({ canvas: document.createElement('canvas'), complete: true })),
    text: vi.fn(async () => ({ text: '', starts: [], pieces: [], whole: true })),
    links: async () => [],
    release: vi.fn(),
    leave: vi.fn(),
  };
  doc = { pageCount: 3, size: SIZE, aPage: page, page: async () => page, textOf: vi.fn(async () => ({ text: '', starts: [] })) };
  box = document.body.appendChild(document.createElement('div'));
});
afterEach(() => {
  if (app) unmount(app);
  app = null;
  box.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it('shows at most 1,000 pages, and says so without catching the focus on the way', async () => {
  doc.pageCount = 5000;
  await show();
  expect(box.querySelector('.count').textContent).toBe('of 1000');
  const link = box.querySelector('.cut a');
  expect(link.getAttribute('href')).toBe('/a');
  expect(link.tabIndex).toBe(-1);
});

it('lets the focus go on to the download from the last page', async () => {
  await show({ cut: true, start: 2 });
  expect(box.querySelector('.cut a').tabIndex).toBe(0);
});

it('gives back the pictures of a page once it is drawn, and its canvas when it is gone', async () => {
  doc.pageCount = 1;
  await show();
  expect(box.querySelectorAll('canvas')).toHaveLength(1);
  expect(doc.aPage.release).toHaveBeenCalledTimes(1);
  empty.mockClear();
  const canvas = box.querySelector('canvas');
  unmount(app);
  app = null;
  expect(empty).toHaveBeenCalledWith(canvas);
  expect(doc.aPage.leave).toHaveBeenCalledTimes(1);
});

it('draws a page once more when it comes into view and others had left too little for it', async () => {
  const drawn = [0, 0, 0];
  const pages = drawn.map((_, i) => ({ ...doc.aPage, draw: async () => (drawn[i]++, { canvas: document.createElement('canvas'), complete: i !== 1, crowded: i === 1 }) }));
  doc.page = async (index) => pages[index];
  await show();
  expect(drawn.slice(0, 2)).toEqual([1, 1]);
  button('Next page').click();
  // At once, before those that are read ahead take what became free.
  await settle();
  await settle();
  expect(drawn[1]).toBe(2);
  // It is still not complete, and is not drawn on and on.
  await settle(1000);
  expect(drawn[1]).toBe(2);
});

it('says that it draws a page when that takes a moment, and only then', async () => {
  let done;
  doc.aPage.draw = () => new Promise((resolve) => (done = () => resolve({ canvas: document.createElement('canvas'), complete: true })));
  await show();
  const busy = () => [...box.querySelectorAll('.busy')].map((n) => [n.textContent, n.getAttribute('aria-live')]);
  expect(busy()[0]).toEqual(['', 'polite']);
  await settle(600);
  // Read aloud for the page someone looks at.
  expect(busy().slice(0, 2)).toEqual([['Drawing page 1…', 'polite'], ['Drawing page 2…', 'off']]);
  done();
  await settle();
  expect(busy().map(([text]) => text)).toContain('');
});

it('says so when a page cannot be drawn again in another size', async () => {
  vi.spyOn(console, 'warn').mockImplementation(() => {});
  doc.pageCount = 1;
  await show();
  doc.aPage.draw = async () => {
    throw new Error();
  };
  button('Zoom in').click();
  await settle(200);
  expect(box.querySelector('.partly').textContent).toContain('less sharp');
  expect(box.querySelectorAll('canvas')).toHaveLength(1);
});

it('stops laying out the text of a page that is gone', async () => {
  doc.pageCount = 1;
  await show();
  const [, signal] = doc.aPage.text.mock.calls[0];
  expect(signal.aborted).toBe(false);
  unmount(app);
  app = null;
  expect(signal.aborted).toBe(true);
});

it('says so when not all of the text is there', async () => {
  doc.pageCount = 1;
  doc.aPage.text = async () => ({ text: '', starts: [], pieces: [], whole: false });
  await show();
  expect(box.querySelector('.partly').textContent).toContain('Not all text');
});

it('says what is wrong with a page', async () => {
  vi.spyOn(console, 'warn').mockImplementation(() => {});
  doc.pageCount = 1;
  doc.aPage.draw = async () => ({ canvas: document.createElement('canvas'), complete: false });
  await show();
  expect(box.querySelector('.partly').textContent).toContain('not complete');
  unmount(app);
  doc.aPage.draw = async () => {
    throw Object.assign(new Error(), { reason: 'slow' });
  };
  await show();
  expect(box.querySelector('.failed').textContent).toContain('too long to draw');
});

it.each(['Close the search', 'closing the document'])('stops a search on %s', async (how) => {
  doc.pageCount = 500;
  let answer;
  doc.textOf.mockImplementation(() => new Promise((resolve) => (answer = () => resolve({ text: 'a', starts: [0] }))));
  await show();
  button('Search in this document').click();
  await settle();
  const field = box.querySelector('.find input');
  field.value = 'word';
  field.dispatchEvent(new Event('input', { bubbles: true }));
  await settle(200);
  answer();
  await settle();
  expect(doc.textOf).toHaveBeenCalledTimes(2);
  if (button(how)) button(how).click();
  else {
    unmount(app);
    app = null;
  }
  answer();
  await settle();
  expect(doc.textOf).toHaveBeenCalledTimes(2);
});

it('is quiet when it is scrolled while it goes', async () => {
  await show();
  const scroller = box.querySelector('[data-pages]');
  const errors = vi.fn();
  window.addEventListener('error', errors);
  const listeners = vi.spyOn(scroller, 'removeEventListener').mockImplementation(() => {});
  unmount(app);
  app = null;
  await settle();
  scroller.dispatchEvent(new Event('scroll'));
  window.removeEventListener('error', errors);
  listeners.mockRestore();
  expect(errors).not.toHaveBeenCalled();
});
