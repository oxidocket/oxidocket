// SPDX-License-Identifier: MPL-2.0
// @vitest-environment jsdom
import { flushSync, mount, tick, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('./pdfDocument.js', () => ({ MAX_PAGES: 1000, maxPixels: () => 2 ** 22, empty: vi.fn() }));
vi.mock(import('./pageLayout.js'), async (original) => {
  const actual = await original();
  return { ...actual, arrange: vi.fn(actual.arrange) };
});
import { arrange } from './pageLayout.js';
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

describe('pages that share what they may cost', () => {
  let pages;
  /** The page in view gets all; `short` are those that get too little when they are read ahead. */
  const showPages = async (short, count = 3) => {
    doc.pageCount = count;
    pages = Array.from({ length: count }, (_, i) => {
      const page = { ...doc.aPage, release: vi.fn(), drawn: 0 };
      page.draw = async (size, distance, signal, onyield) => {
        Object.assign(page, { drawn: page.drawn + 1, onyield, canvas: document.createElement('canvas') });
        const crowded = short.includes(i) && distance() > 0;
        return { canvas: Object.assign(page.canvas, size), complete: !crowded, crowded };
      };
      return page;
    });
    doc.page = async (index) => pages[index];
    await show();
  };
  const go = async (label) => {
    button(label).click();
    await settle();
    await settle();
  };
  const notes = () => [...box.querySelectorAll('.leaf')].map((leaf) => !!leaf.querySelector('.partly'));

  it('are drawn once more, at once, when they come into view', async () => {
    await showPages([1]);
    expect(notes()).toEqual([false, true]);
    // At once, before those that are read ahead take what became free.
    await go('Next page');
    expect(pages[1].drawn).toBe(2);
    expect(notes()).toEqual([false, false, false]);
    await settle(1000);
    expect(pages.map((page) => page.drawn)).toEqual([1, 2, 1]);
  });

  it('are drawn again each time others left them too little', async () => {
    await showPages([1]);
    await go('Next page');
    await go('Previous page');
    pages[1].onyield();
    await settle();
    await settle();
    expect(pages[1].drawn).toBe(3);
    expect(notes().slice(0, 2)).toEqual([false, true]);
    await go('Next page');
    expect(pages[1].drawn).toBe(4);
    expect(notes()[1]).toBe(false);
  });

  it('are drawn again when the reader was elsewhere as that began, and is back when it ends', async () => {
    await showPages([1]);
    const { draw } = pages[1];
    pages[1].draw = (size, _, ...more) => ((pages[1].draw = draw), draw(size, () => 1, ...more));
    await go('Next page');
    await settle(500);
    await settle(500);
    expect(pages[1].drawn).toBe(3);
    expect(notes()[1]).toBe(false);
  });

  it('give back their picture at once when they have to give way', async () => {
    await showPages([]);
    const { canvas } = pages[1];
    empty.mockClear();
    pages[1].release.mockClear();
    pages[1].onyield();
    expect(empty).toHaveBeenCalledWith(canvas);
    expect(pages[1].release).toHaveBeenCalled();
    await settle();
    await settle();
    expect(pages[1].drawn).toBe(2);
  });

  it('say that they are drawn when that takes a moment, and lay out their text only once', async () => {
    await showPages([]);
    const { draw } = pages[1];
    const ready = Promise.withResolvers();
    pages[1].draw = async (...args) => (await ready.promise, draw(...args));
    const busy = () => box.querySelectorAll('.busy')[1].textContent;
    const texts = doc.aPage.text.mock.calls.length;
    pages[1].onyield();
    await settle(400);
    expect(busy()).toBe('');
    await settle(200);
    expect(busy()).toBe('Drawing page 2…');
    ready.resolve();
    await settle();
    await settle();
    expect(busy()).toBe('');
    expect(doc.aPage.text).toHaveBeenCalledTimes(texts);
  });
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

describe('while someone scrolls', () => {
  // A page is 580 wide here, and as high as this times its height over its width.
  const [HEIGHT, GAP] = [725, 12];
  const topOf = (index) => GAP + index * (HEIGHT + GAP);
  let scroller, places, sizes;
  /** Pages that say how large they are only when `meet` lets them. */
  const showLong = async (props) => {
    doc.pageCount = 20;
    sizes = Array.from({ length: 20 }, () => Promise.withResolvers());
    doc.page = async (index) => ({ ...doc.aPage, size: await sizes[index].promise });
    vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockReturnValue(50);
    await show(props);
    scroller = box.querySelector('[data-pages]');
    places = [];
    let top = 0;
    Object.defineProperty(scroller, 'scrollTop', { get: () => top, set: (to) => places.push((top = to)) });
    // As a browser does, which moves it without a word to us but the event.
    scroller.moveTo = async (to) => {
      top = to;
      scroller.dispatchEvent(new Event('scroll'));
      await settle();
    };
  };
  const meet = async (index, height) => {
    sizes[index].resolve({ width: 800, height });
    await settle();
    await settle();
  };

  // WebKit moves smoothly for a key, and stops where anyone sets the place.
  it('does not touch the place', async () => {
    await showLong();
    for (const to of [40, 200, 900, 1500]) await scroller.moveTo(to);
    await settle(1000);
    expect(places).toEqual([]);
  });

  it('sees that the beginning is reached, also at one bound', async () => {
    await showLong();
    await scroller.moveTo(topOf(5));
    expect(box.querySelector('.entry input').value).toBe('6');
    await scroller.moveTo(0);
    expect(box.querySelector('.entry input').value).toBe('1');
    expect(box.querySelector('.leaf').getAttribute('aria-label')).toBe('Page 1 of 20');
  });

  it('does not touch it for a page below that has another size', async () => {
    await showLong();
    await scroller.moveTo(200);
    await meet(1, 500);
    expect(box.querySelectorAll('.leaf')[1].style.height).toBe(`${HEIGHT / 2}px`);
    await settle(1000);
    await meet(2, 500);
    expect(places).toEqual([]);
  });

  it('waits with a page above that has another size, and then keeps what is in view', async () => {
    await showLong();
    await scroller.moveTo(topOf(3) + 100);
    await meet(2, 2000);
    expect(places).toEqual([]);
    await settle(100);
    await scroller.moveTo(topOf(3) + 200);
    await settle(100);
    expect(places).toEqual([]);
    await settle(100);
    expect(places).toEqual([topOf(3) + 200 + HEIGHT]);
    // That was not someone who scrolls.
    scroller.dispatchEvent(new Event('scroll'));
    await meet(1, 2000);
    expect(places).toEqual([topOf(3) + 200 + HEIGHT]);
  });

  it('lays out the pages once for a size that waited, and not after each time someone scrolls', async () => {
    await showLong();
    await scroller.moveTo(topOf(3) + 100);
    await meet(2, 2000);
    await settle(1000);
    expect(places).toHaveLength(1);
    arrange.mockClear();
    await scroller.moveTo(topOf(3) + 2000);
    await settle(1000);
    expect(arrange).not.toHaveBeenCalled();
  });

  it.each([
    ['ends sooner', 'Fit to width', { width: 800, height: 100 }],
    ['is wider', 'Zoom in', { width: 8000, height: 1000 }],
  ])('waits, too, with a page below when the document %s with it', async (_, zoom, size) => {
    await showLong();
    button(zoom).click();
    await settle();
    await scroller.moveTo(1e6);
    const { style } = scroller.querySelector('.pages');
    const extent = () => [style.width, style.height].join();
    const before = extent();
    await scroller.moveTo(Number.parseFloat(style.height) - 700);
    places = [];
    sizes[19].resolve(size);
    await settle();
    await settle();
    expect([extent(), places]).toEqual([before, []]);
    await settle(200);
    expect(extent()).not.toBe(before);
    expect(places).toHaveLength(1);
  });

  it('keeps what is in view at once when nobody does', async () => {
    await showLong();
    await scroller.moveTo(topOf(3) + 100);
    await settle(1000);
    await meet(2, 2000);
    expect(places).toEqual([topOf(3) + 100 + HEIGHT]);
  });

  it('goes to another page at once, with the sizes that were waiting', async () => {
    await showLong();
    await scroller.moveTo(topOf(3) + 100);
    await meet(2, 2000);
    button('Next page').click();
    await settle();
    expect(places).toEqual([topOf(4) - GAP + HEIGHT]);
    await settle(1000);
    expect(places).toHaveLength(1);
  });

  it('does not touch the place when only the height of the view changes', async () => {
    await showLong();
    await scroller.moveTo(900);
    vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(650);
    resized();
    await settle(1000);
    expect(places).toEqual([]);
  });

  it('gets to the end with End, also when the last pages turn out larger on the way', async () => {
    await showLong();
    const press = (key) => scroller.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }));
    const end = topOf(20) - 700;
    press('End');
    await scroller.moveTo(end - 300);
    await meet(19, 2000);
    await scroller.moveTo(end);
    expect(places).toEqual([]);
    await settle(200);
    expect(places).toEqual([end + HEIGHT]);
    // And stays there when one more does.
    await meet(18, 2000);
    expect(places).toEqual([end + HEIGHT, end + 2 * HEIGHT]);
  });

  it('says that this is the last page, and does not go there again', async () => {
    await showLong();
    scroller.dispatchEvent(new KeyboardEvent('keydown', { key: 'End', bubbles: true }));
    await scroller.moveTo(topOf(20) - 1000);
    for (const index of [17, 18, 19]) await meet(index, 2000);
    // The end as it was, which is no longer near it.
    await scroller.moveTo(topOf(17));
    await settle(200);
    expect(box.querySelector('.entry input').value).toBe('20');
    places = [];
    await scroller.moveTo(900);
    await settle(1000);
    expect(places).toEqual([]);
  });

  it('goes to the page that is asked for after End', async () => {
    await showLong();
    scroller.dispatchEvent(new KeyboardEvent('keydown', { key: 'End', bubbles: true }));
    await scroller.moveTo(900);
    button('Next page').click();
    await settle(1000);
    expect(places).toEqual([topOf(2) - GAP]);
  });

  it.each([
    ['another key', () => new KeyboardEvent('keydown', { key: 'PageUp', bubbles: true })],
    ['the wheel', () => new WheelEvent('wheel', { bubbles: true })],
    ['the scroll bar', () => new Event('pointerdown', { bubbles: true })],
  ])('does not go to the end when %s follows End', async (_, event) => {
    await showLong();
    scroller.dispatchEvent(new KeyboardEvent('keydown', { key: 'End', bubbles: true }));
    scroller.dispatchEvent(event());
    await scroller.moveTo(900);
    await settle(1000);
    expect(places).toEqual([]);
  });

  it('stays at the note under the last page', async () => {
    await showLong({ cut: true });
    await scroller.moveTo(topOf(20) - 700 + 50);
    vi.spyOn(HTMLElement.prototype, 'clientHeight', 'get').mockReturnValue(690);
    resized();
    await settle(1000);
    expect(places).toEqual([]);
  });

  it('goes where someone asks, also when the browser has moved on without a word', async () => {
    await showLong();
    await scroller.moveTo(900);
    scroller.scrollTop = 950;
    places = [];
    button('Fit to width').click();
    await settle();
    expect(places).toEqual([900]);
  });

  it('is over when the document is closed', async () => {
    await showLong();
    await scroller.moveTo(900);
    unmount(app);
    app = null;
    expect(vi.getTimerCount()).toBe(0);
  });
});
