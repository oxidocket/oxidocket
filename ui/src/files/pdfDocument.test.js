// SPDX-License-Identifier: MPL-2.0
// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

// What we let PDF.js do. It cannot draw here, so another stands in for it and
// writes down how it is used; the browser flows use the real one.
const pdfjs = vi.hoisted(() => ({ options: null, renders: [], workers: [], annotations: [], text: [], pageCount: 3, silent: [], frames: true, inWorker: true }));
vi.mock('pdfjs-dist/legacy/build/pdf.min.mjs', () => {
  class RenderingCancelledException extends Error {}
  const viewport = { width: 100, height: 200, scale: 1, convertToViewportPoint: (x, y) => [x, 200 - y] };
  const page = {
    getViewport: () => viewport,
    cleanup: vi.fn(),
    getAnnotations: async () => pdfjs.annotations,
    streamTextContent: () => {
      let sent = 0;
      return { getReader: () => ({ cancel: async () => {}, read: async () => (sent < pdfjs.text.length ? { value: { items: pdfjs.text[sent++], styles: {}, lang: null } } : pdfjs.endless ? new Promise(() => {}) : { done: true }) }) };
    },
    render(params) {
      const { promise, resolve, reject } = Promise.withResolvers();
      const task = { promise, isWorkerRendering: pdfjs.inWorker, cancel: vi.fn(() => reject(new RenderingCancelledException())), finish: resolve };
      pdfjs.renders.push({ params, task });
      // As PDF.js does: for each frame, and when it draws in the page itself.
      task.frame = () => {
        try {
          new pdfjs.options.CanvasFactory({}).getNoAlphaContext(params.canvas);
          task.onFrame?.();
        } catch (e) {
          reject(e);
        }
      };
      return task;
    },
  };
  return {
    AnnotationMode: { DISABLE: 0, ENABLE: 1, ENABLE_FORMS: 2, ENABLE_STORAGE: 3 },
    VerbosityLevel: { ERRORS: 0 },
    GlobalWorkerOptions: { rendererPorts: [] },
    PDFDataRangeTransport: class {},
    PDFWorker: { create: () => ({ destroy: vi.fn() }) },
    RenderingCancelledException,
    TextLayer: class {
      static cleanup() {}
      textDivs = [];
      constructor({ textContentSource }) {
        this.source = textContentSource;
      }
      async render() {
        for await (const { items } of this.source) {
          pdfjs.portions?.push(items.length);
          for (const _ of items) this.textDivs.push(document.createElement('span'));
        }
      }
    },
    getDocument(options) {
      pdfjs.options = options;
      return { promise: pdfjs.opening ?? Promise.resolve({ numPages: pdfjs.pageCount, getPage: async () => page, getPageIndex: async () => 1, getDestination: async () => [{}] }), destroy: async () => {} };
    },
  };
});
const fakeWorker = vi.hoisted(() => (name) => ({
  default: class extends EventTarget {
    name = name;
    terminate = vi.fn();
    constructor() {
      super();
      pdfjs.workers.push(this);
    }
    asked = [];
    postMessage(data) {
      this.asked.push(data);
      if (data === 'ping' && !pdfjs.silent.includes(name)) queueMicrotask(() => this.say('pong'));
    }
    say(data) {
      this.dispatchEvent(new MessageEvent('message', { data }));
    }
  },
}));
vi.mock('./pdfReader.worker.js?worker', () => fakeWorker('reader'));
vi.mock('./pdfPainter.worker.js?worker', () => fakeWorker('painter'));
const file = vi.hoisted(() => ({ close: null, waiting: false }));
vi.mock('./rangeFile.js', async (original) => ({ ...(await original()), openFile: async () => Object.assign(file, { size: 4, start: new Uint8Array(4), read: async () => null }) }));

import { GlobalWorkerOptions } from 'pdfjs-dist/legacy/build/pdf.min.mjs';
import { MAX_PIXELS } from './pageLayout.js';
import { MAX_PAGES, maxPixels, openPdf } from './pdfDocument.js';

const SIZE = { width: 10, height: 20 };
let leaving;
let onproblem;
let coarse;
let opened;
const settle = () => vi.advanceTimersByTimeAsync(0);
const open = async () => (opened = await openPdf('/api/v1/a', { signal: leaving.signal, onproblem }));
const problem = () => onproblem.mock.calls[0]?.[0].reason;
const drawPage = async (signal = leaving.signal, index = 0) => {
  const page = await opened.page(index);
  const drawing = page.draw(SIZE, () => 0, signal);
  drawing.catch(() => {});
  await settle();
  return { drawing, ...pdfjs.renders.at(-1) };
};

beforeEach(() => {
  vi.useFakeTimers();
  Object.assign(pdfjs, { options: null, renders: [], workers: [], annotations: [], text: [], pageCount: 3, silent: [], inWorker: true, opening: null, endless: false });
  Object.assign(file, { close: vi.fn(), waiting: false });
  leaving = new AbortController();
  onproblem = vi.fn();
  coarse = false;
  vi.stubGlobal('matchMedia', () => ({ matches: coarse }));
  vi.stubGlobal('OffscreenCanvas', class { getContext() { return {}; } });
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue({});
});
afterEach(async () => {
  leaving.abort();
  await settle();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe('what a document may do', () => {
  it('runs without WebAssembly, forms and XFA, and loads only our own files', async () => {
    await open();
    expect(pdfjs.options).toMatchObject({ useWasm: false, enableXfa: false, enableWebGPU: false, disableAutoFetch: true, disableStream: true });
    expect(pdfjs.options).not.toHaveProperty('enableScripting');
    expect(pdfjs.options).not.toHaveProperty('url');
    for (const name of ['cMapUrl', 'standardFontDataUrl', 'iccUrl', 'wasmUrl']) expect(pdfjs.options[name]).toMatch(/^\/(?!\/)/);
    const { params } = await drawPage();
    expect(params.annotationMode).toBe(1);
  });

  it('offers only links that our own check allows, and that name their whole address', async () => {
    const rect = [10, 20, 30, 60];
    const link = (more) => ({ subtype: 'Link', rect, ...more });
    pdfjs.annotations = [
      ...['javascript:alert(1)', 'data:text/html,a', 'file:///etc/passwd', '/api/v1/me', '//evil.example', 'admin', 'vbscript:a', 'https://'].map((url) => link({ url })),
      { subtype: 'Widget', url: 'https://example.com/form', rect },
      link({ url: 'https://example.com/a' }),
      link({ url: 'mailto:a@example.com' }),
      link({ url: 'javascript:alert(1)', dest: 'chapter' }),
    ];
    await open();
    const links = await (await opened.page(0)).links();
    expect(links.map((l) => l.href ?? l.target)).toEqual(['https://example.com/a', 'mailto:a@example.com', 'chapter']);
    expect(links[0].style).toBe('left: 10%; top: 70%; width: 20%; height: 20%');
    pdfjs.annotations = Array.from({ length: 1500 }, () => link({ url: 'https://example.com/a' }));
    expect(await (await opened.page(0)).links()).toHaveLength(1000);
  });

  it('shows at most 1,000 pages', () => expect(MAX_PAGES).toBe(1000));

  it('gives at most 20,000 pieces of text, and 200,000 characters', async () => {
    pdfjs.text = Array.from({ length: 5 }, () => Array.from({ length: 9000 }, () => ({ str: 'a' })));
    await open();
    expect((await opened.textOf(0)).starts).toHaveLength(20_000);
    const lay = async () => {
      const text = (await opened.page(0)).text(document.createElement('div'));
      await vi.advanceTimersByTimeAsync(5000);
      return text;
    };
    expect(await lay()).toMatchObject({ whole: false, pieces: { length: 20_000 } });
    pdfjs.text = [Array.from({ length: 500 }, () => ({ str: 'x'.repeat(500) }))];
    expect((await opened.textOf(1)).text).toHaveLength(200_000);
    pdfjs.text = [[{ str: 'x'.repeat(1e6) }]];
    expect((await opened.textOf(2)).text).toHaveLength(200_000);
    expect((await lay()).whole).toBe(false);
    // Nothing more is read then.
    pdfjs.text = [[{ str: 'x'.repeat(200_000) }, ...Array.from({ length: 9 }, () => ({ str: 'y' }))]];
    expect(await lay()).toMatchObject({ whole: false, pieces: { length: 1 } });
    pdfjs.text = [[{ str: 'short' }]];
    expect((await lay()).whole).toBe(true);
  });

  it('forgets the text of other pages before a long document fills the memory', async () => {
    await open();
    pdfjs.text = [[{ str: 'x'.repeat(200_000) }]];
    const first = opened.textOf(0);
    for (let i = 0; i < 100; i++) await opened.textOf(i);
    expect(opened.textOf(0)).toBe(first);
    await opened.textOf(100);
    expect(opened.textOf(0)).not.toBe(first);
  });

  it('lays the text in portions, so that the browser gets its turn', async () => {
    pdfjs.text = [Array.from({ length: 1000 }, () => ({ str: 'x'.repeat(50) }))];
    await open();
    const page = await opened.page(0);
    pdfjs.portions = [];
    const text = page.text(document.createElement('div'));
    await vi.advanceTimersByTimeAsync(2000);
    await text;
    expect(Math.max(...pdfjs.portions)).toBe(80);
    pdfjs.portions = [];
    const passed = new AbortController();
    const left = page.text(document.createElement('div'), passed.signal);
    await settle();
    passed.abort();
    await vi.advanceTimersByTimeAsync(2000);
    expect((await left).pieces.length).toBeLessThan(200);
  });

  it('limits pictures and canvases, more so on a phone', async () => {
    await open();
    expect([pdfjs.options.maxImageSize, pdfjs.options.canvasMaxAreaInBytes, maxPixels()]).toEqual([2 ** 27, 4 * MAX_PIXELS.desktop, MAX_PIXELS.desktop]);
    coarse = true;
    await open();
    expect([pdfjs.options.maxImageSize, pdfjs.options.canvasMaxAreaInBytes, maxPixels()]).toEqual([2 ** 25, 4 * MAX_PIXELS.phone, MAX_PIXELS.phone]);
  });
});

describe('drawing', () => {
  it('is only done by a worker of the document', async () => {
    await open();
    expect(pdfjs.workers.map((w) => w.name)).toEqual(['reader', 'painter']);
    expect(GlobalWorkerOptions.rendererPorts).toEqual([]);
    pdfjs.inWorker = false;
    const { drawing, task } = await drawPage();
    task.frame();
    await expect(drawing).rejects.toMatchObject({ reason: 'code' });
    expect(() => new pdfjs.options.CanvasFactory({}).create(1, 1)).toThrow();
  });

  it('uses the graphics processor, without which WebKit takes minutes', async () => {
    await open();
    expect(pdfjs.options.enableHWA).toBe(true);
  });

  it('is not tried in a browser that cannot draw in a worker', async () => {
    vi.stubGlobal('OffscreenCanvas', undefined);
    await expect(open()).rejects.toMatchObject({ reason: 'browser' });
    expect(pdfjs.workers).toEqual([]);
  });

  it('gives the page, and can be told to stop', async () => {
    await open();
    const first = await drawPage();
    first.task.frame();
    first.task.finish();
    expect(await first.drawing).toEqual({ canvas: first.params.canvas, complete: true });
    const passed = new AbortController();
    const second = await drawPage(passed.signal);
    passed.abort();
    await expect(second.drawing).rejects.toMatchObject({ name: 'AbortError' });
    expect(second.task.cancel).toHaveBeenCalled();
    expect(second.params.canvas.width).toBe(0);
    expect(pdfjs.workers[0].terminate).not.toHaveBeenCalled();
  });

  it('goes on for one page of a document at a time, so that its costs are its own', async () => {
    await open();
    await drawPage();
    await drawPage(leaving.signal, 1);
    expect(pdfjs.renders).toHaveLength(1);
    pdfjs.renders[0].task.finish();
    await settle();
    expect(pdfjs.renders).toHaveLength(2);
  });

  it('shows what is there from time to time, which is all there is of a page that takes too long', async () => {
    await open();
    expect((await drawPage()).params.partialFrames).toBe(true);
  });

  it('goes on for at most two pages at once in all documents, and one on a phone', async () => {
    const all = [await open(), await open(), await open()];
    const ends = [];
    for (const each of all) {
      opened = each;
      ends.push(await drawPage());
    }
    expect(pdfjs.renders).toHaveLength(2);
    pdfjs.renders[0].task.finish();
    await settle();
    expect(pdfjs.renders).toHaveLength(3);
    coarse = true;
    pdfjs.renders[1].task.finish();
    opened = all[0];
    await drawPage();
    expect(pdfjs.renders).toHaveLength(3);
  });
});

describe('a document that takes too long', () => {
  it('keeps what is drawn of the page, and stays open', async () => {
    await open();
    const { drawing, task, params } = await drawPage();
    task.frame();
    await vi.advanceTimersByTimeAsync(29_000);
    expect(task.cancel).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1500);
    expect(await drawing).toEqual({ canvas: params.canvas, complete: false });
    await vi.advanceTimersByTimeAsync(20_000);
    expect(onproblem).not.toHaveBeenCalled();
  });

  it('says that a page is not complete when a worker says so of this one', async () => {
    await open();
    const [reader, painter] = pdfjs.workers;
    const drawn = async (...said) => {
      const { drawing, task } = await drawPage();
      said.forEach(([worker, lacks]) => worker.say({ lacks }));
      task.finish();
      return (await drawing).complete;
    };
    expect(await drawn([reader, 1], [painter, 99])).toBe(true);
    // The painter answers with what it was told, before PDF.js tells it to draw.
    const { drawing, task } = await drawPage();
    const { drawing: number } = painter.asked.findLast((m) => m.drawing);
    painter.say({ lacks: number });
    task.finish();
    expect((await drawing).complete).toBe(false);
    expect(painter.asked.filter((m) => m.drawing).map((m) => m.drawing)).toEqual([number - 1, number]);
    expect(await drawn()).toBe(true);
    expect(await drawn([reader, 0])).toBe(false);
    // PDF.js may have kept the list, and then the first worker says nothing.
    expect(await drawn()).toBe(false);
  });

  it('draws a page again later when it is costly and another one has the permit', async () => {
    await open();
    const other = await drawPage();
    const elsewhere = await openPdf('/api/v1/b', { signal: leaving.signal, onproblem });
    const painter = pdfjs.workers.at(-1);
    const asked = () => painter.asked.filter((m) => m.drawing).map((m) => [m.drawing, m.permit]);
    const drawing = (await elsewhere.page(0)).draw(SIZE, () => 0, leaving.signal);
    await settle();
    const first = pdfjs.renders.at(-1);
    expect(asked()).toEqual([[1, false]]);
    // An answer about an earlier page is too late.
    painter.say({ costly: 0 });
    expect(first.task.cancel).not.toHaveBeenCalled();
    first.task.frame();
    painter.say({ costly: 1 });
    await settle();
    expect(first.task.cancel).toHaveBeenCalled();
    expect(first.params.canvas.width).toBe(0);
    expect(asked()).toHaveLength(1);
    other.task.finish();
    await other.drawing;
    await settle();
    expect(asked()).toEqual([[1, false], [2, true]]);
    const again = pdfjs.renders.at(-1);
    again.task.finish();
    expect(await drawing).toEqual({ canvas: again.params.canvas, complete: true });
  });

  it('lets others go first when it takes long without the permit', async () => {
    await open();
    const holder = await drawPage();
    const pages = [];
    for (let i = 0; i < 2; i++) {
      const document = await openPdf('/api/v1/b', { signal: leaving.signal, onproblem });
      pages.push({ page: await document.page(0) });
      pages[i].drawing = pages[i].page.draw(SIZE, () => i, leaving.signal);
      await settle();
      if (!i) {
        // Nobody waits.
        await vi.advanceTimersByTimeAsync(4000);
        expect(pdfjs.renders).toHaveLength(2);
      }
    }
    const slow = pdfjs.renders.at(-1);
    await vi.advanceTimersByTimeAsync(3000);
    expect(slow.task.cancel).toHaveBeenCalled();
    expect(pdfjs.renders).toHaveLength(3);
    pdfjs.renders.at(-1).task.finish();
    await pages[1].drawing;
    expect(holder.task.cancel).not.toHaveBeenCalled();
    holder.task.finish();
    await settle();
    pdfjs.renders.at(-1).task.finish();
    expect((await pages[0].drawing).complete).toBe(true);
  });

  it('says so for a page of which there is nothing', async () => {
    await open();
    const { drawing, params } = await drawPage();
    await vi.advanceTimersByTimeAsync(30_500);
    await expect(drawing).rejects.toMatchObject({ reason: 'slow' });
    expect(params.canvas.width).toBe(0);
  });

  it('is stopped by its own messages when they leave no time for timers', async () => {
    await open();
    const { drawing, task } = await drawPage();
    task.frame();
    vi.spyOn(performance, 'now').mockReturnValue(performance.now() + 31_000);
    pdfjs.workers[0].say({});
    expect((await drawing).complete).toBe(false);
  });

  it.each(['reader', 'painter'])('is closed when its %s no longer answers', async (name) => {
    await open();
    const { task } = await drawPage();
    task.frame();
    pdfjs.silent = [name];
    await vi.advanceTimersByTimeAsync(36_000);
    expect(problem()).toBe('slow');
    for (const worker of pdfjs.workers) expect(worker.terminate).toHaveBeenCalled();
  });

  it('is closed when it does not even open', async () => {
    pdfjs.opening = new Promise(() => {});
    const opening = open();
    opening.catch(() => {});
    await vi.advanceTimersByTimeAsync(30_500);
    await expect(opening).rejects.toMatchObject({ reason: 'slow' });
    for (const worker of pdfjs.workers) expect(worker.terminate).toHaveBeenCalled();
  });

  it('is not blamed for a slow server', async () => {
    await open();
    file.waiting = true;
    const { task } = await drawPage();
    await vi.advanceTimersByTimeAsync(90_000);
    expect(task.cancel).not.toHaveBeenCalled();
  });

  it('gives the text there is by then', async () => {
    pdfjs.text = [[{ str: 'so far' }]];
    pdfjs.endless = true;
    await open();
    const text = opened.textOf(0);
    await vi.advanceTimersByTimeAsync(30_500);
    expect((await text).text).toBe('so far');
  });
});

describe('closing', () => {
  it('ends both workers and the loading', async () => {
    await open();
    leaving.abort();
    for (const worker of pdfjs.workers) expect(worker.terminate).toHaveBeenCalled();
    expect(file.close).toHaveBeenCalled();
    await settle();
    expect(onproblem).not.toHaveBeenCalled();
  });

  it('happens when a worker breaks', async () => {
    await open();
    pdfjs.workers[1].dispatchEvent(new Event('error'));
    await settle();
    expect(problem()).toBe('damaged');
    for (const worker of pdfjs.workers) expect(worker.terminate).toHaveBeenCalled();
  });

  it('happens when the workers do not start', async () => {
    pdfjs.silent = ['painter'];
    const opening = open();
    opening.catch(() => {});
    await settle();
    pdfjs.workers[1].dispatchEvent(new Event('error'));
    await expect(opening).rejects.toMatchObject({ reason: 'code' });
    expect(pdfjs.options).toBeNull();
  });
});
