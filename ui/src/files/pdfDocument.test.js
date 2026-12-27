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
      const stream = { ended: false, canceled: false };
      pdfjs.streams.push(stream);
      const end = () => ((stream.ended = true), { done: true });
      const canceled = Promise.withResolvers();
      return {
        getReader: () => ({
          cancel: async () => ((stream.canceled = true), canceled.resolve(end())),
          read: async () => (stream.ended ? end() : sent < pdfjs.text.length ? { value: { items: pdfjs.text[sent++], styles: {}, lang: null } } : pdfjs.endless ? canceled.promise : end()),
        }),
      };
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
  const GlobalWorkerOptions = {
    set rendererPorts(ports) {
      if (!ports.every((port) => pdfjs.workers.includes(port))) throw new Error('PDF.js takes only a real worker here');
      this.ports = ports;
    },
    get rendererPorts() {
      return this.ports;
    },
  };
  /** Asks a worker, which never answers. */
  const ask = (port, action) =>
    new Promise((resolve) => {
      const callbackId = ++pdfjs.asked;
      const ending = new AbortController();
      pdfjs.pending.add(action);
      port.addEventListener('message', ({ data }) => {
        if (!data.callback || data.callbackId !== callbackId || data.targetName !== 'page') return;
        pdfjs.pending.delete(action);
        ending.abort();
        resolve();
      }, { signal: ending.signal });
      port.postMessage({ sourceName: 'page', targetName: 'worker', action, callbackId });
    });
  return {
    AnnotationMode: { DISABLE: 0, ENABLE: 1, ENABLE_FORMS: 2, ENABLE_STORAGE: 3 },
    VerbosityLevel: { ERRORS: 0 },
    GlobalWorkerOptions,
    PDFDataRangeTransport: class {},
    PDFWorker: {
      create({ port }) {
        const worker = { port, destroy: vi.fn() };
        pdfjs.readers.push(worker);
        return worker;
      },
    },
    RenderingCancelledException,
    TextLayer: class {
      static layers = new Set();
      static cleanup() {
        if (!this.layers.size) pdfjs.layers = 0;
      }
      textDivs = [];
      constructor({ textContentSource }) {
        this.source = textContentSource;
        pdfjs.layers++;
      }
      async render() {
        const { layers } = Object.getPrototypeOf(this).constructor;
        layers.add(this);
        for await (const { items } of this.source) {
          pdfjs.portions?.push(items.length);
          for (const _ of items) this.textDivs.push(document.createElement('span'));
        }
        layers.delete(this);
      }
    },
    getDocument(options) {
      pdfjs.options = options;
      ask(options.worker.port, 'to read');
      return { promise: pdfjs.opening ?? Promise.resolve({ numPages: pdfjs.pageCount, getPage: async () => page, getPageIndex: async () => 1, getDestination: async () => [{}] }), destroy: () => ask(options.worker.port, 'Terminate') };
    },
  };
});
const fakeWorker = vi.hoisted(() => (name) => ({
  default: class extends EventTarget {
    name = name;
    // As in WebKit: a worker that has ended hears nothing at all.
    terminate = vi.fn(() => (this.dispatchEvent = () => true));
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
const broke = vi.hoisted(() => ({ last: null }));
vi.mock('./broken.js', async (original) => {
  const { createBroken } = await original();
  return { createBroken: () => (broke.last = createBroken()) };
});
const file = vi.hoisted(() => ({ close: null, waiting: false }));
vi.mock('./rangeFile.js', async (original) => ({ ...(await original()), openFile: async (_url, { signal }) => ((file.asked = signal), await file.arrives, Object.assign(file, { size: 4, start: new Uint8Array(4), read: async () => null })) }));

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
  Object.assign(pdfjs, { options: null, renders: [], workers: [], annotations: [], text: [], streams: [], layers: 0, pending: new Set(), readers: [], asked: 0, pageCount: 3, silent: [], inWorker: true, opening: null, endless: false });
  Object.assign(file, { close: vi.fn(), waiting: false, arrives: null });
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
    expect(await first.drawing).toMatchObject({ canvas: first.params.canvas, complete: true });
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
    expect(await drawing).toMatchObject({ canvas: params.canvas, complete: false });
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

  it('keeps no answer for as long as the document is open', async () => {
    await open();
    expect(broke.last.waiting).toBe(0);
    const good = await drawPage();
    expect(broke.last.waiting).toBeGreaterThan(0);
    good.task.finish();
    await good.drawing;
    expect(broke.last.waiting).toBe(0);

    const leaving = new AbortController();
    const canceled = await drawPage(leaving.signal);
    leaving.abort();
    await expect(canceled.drawing).rejects.toMatchObject({ name: 'AbortError' });
    expect(broke.last.waiting).toBe(0);

    const { drawing } = await drawPage();
    pdfjs.workers[0].dispatchEvent(new Event('error'));
    await expect(drawing).rejects.toMatchObject({ reason: 'damaged' });
    await expect(opened.page(1)).rejects.toMatchObject({ reason: 'damaged' });
    expect(broke.last.waiting).toBe(0);
  });

  it('is let go when it breaks, though its viewer is still there', async () => {
    const removed = vi.spyOn(leaving.signal, 'removeEventListener');
    await open();
    expect(removed).not.toHaveBeenCalled();
    pdfjs.workers[0].dispatchEvent(new Event('error'));
    await settle();
    expect(problem()).toBe('damaged');
    expect(removed).toHaveBeenCalledWith('abort', expect.any(Function));
  });

  it('tells a page that it has to give way, for as long as it is there', async () => {
    await open();
    const page = await opened.page(1);
    const [reader] = pdfjs.workers;
    const giveWay = vi.fn();
    page.draw(SIZE, () => 2, leaving.signal, giveWay).catch(() => {});
    await settle();
    expect(reader.asked).toContainEqual({ here: 1, current: false });
    reader.say({ yields: 0 });
    expect(giveWay).not.toHaveBeenCalled();
    reader.say({ yields: 1 });
    expect(giveWay).toHaveBeenCalledTimes(1);
    page.leave();
    reader.say({ yields: 1 });
    expect(giveWay).toHaveBeenCalledTimes(1);
  });

  it('says when a page is gone, which is judged anew when it comes back', async () => {
    await open();
    const page = await opened.page(1);
    const [reader] = pdfjs.workers;
    const draw = async () => {
      const drawing = page.draw(SIZE, () => 0, leaving.signal);
      await settle();
      return { drawing, ...pdfjs.renders.at(-1) };
    };
    const first = await draw();
    reader.say({ lacks: 1 });
    first.task.finish();
    expect((await first.drawing).complete).toBe(false);
    page.leave();
    expect(reader.asked.at(-1)).toEqual({ gone: 1 });
    const again = await draw();
    expect(reader.asked).toContainEqual({ here: 1, current: true });
    reader.say({ reads: 1 });
    again.task.finish();
    expect((await again.drawing).complete).toBe(true);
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
    expect(await drawing).toMatchObject({ canvas: again.params.canvas, complete: true });
  });

  /** Two documents that both want the permit: the one that has it, and one that waits. */
  async function rivals() {
    const all = [];
    for (let i = 0; i < 2; i++) {
      await open();
      const painter = pdfjs.workers.at(-1);
      all.push({ painter, ...(await drawPage()), told: () => painter.asked.splice(0).filter((m) => m !== 'ping') });
    }
    const [first, second] = all;
    second.painter.say({ costly: 1 });
    await settle();
    for (const { told } of all) told();
    return { first, second };
  }

  it('draws a page again when it needs more memory, one such page at a time in all documents', async () => {
    const all = [];
    for (let i = 0; i < 2; i++) {
      await open();
      const painter = pdfjs.workers.at(-1);
      all.push({ painter, ...(await drawPage()), told: () => painter.asked.splice(0).filter((m) => m !== 'ping' && !m.action) });
    }
    const [first, second] = all;
    const [{ room }] = first.told();
    expect(room).toBe(2 ** 25);
    second.told();
    first.painter.say({ large: 7 });
    await settle();
    expect(first.told()).toEqual([]);
    first.painter.say({ large: 1 });
    await settle();
    // It gives back what it had, and has three times the room.
    expect(first.told()).toEqual([{ ended: 1 }, { drawing: 2, permit: expect.any(Boolean), large: true, room: 3 * room }]);
    second.painter.say({ large: 1 });
    await settle();
    expect(second.told()).toEqual([{ ended: 1 }]);
    pdfjs.renders.at(-1).task.finish();
    expect((await first.drawing).complete).toBe(true);
    await settle();
    expect(second.told()).toEqual([expect.objectContaining({ drawing: 2, large: true })]);
    pdfjs.renders.at(-1).task.finish();
    await second.drawing;
  });
  it('lets costly pages take turns, and counts only the time they work', async () => {
    const { first, second } = await rivals();
    await vi.advanceTimersByTimeAsync(500);
    expect(first.told()).toEqual([{ hold: 1 }]);
    // Until it has stopped, nobody else begins. An answer about another page is none.
    first.painter.say({ held: 7 });
    await settle();
    expect(second.told()).toEqual([]);
    first.painter.say({ held: 1 });
    await settle();
    expect(second.told()).toEqual([expect.objectContaining({ drawing: 2, permit: true })]);
    first.task.frame();
    pdfjs.renders.at(-1).task.frame();
    let turns = 0;
    // 25 seconds for each.
    for (; turns < 50; turns++) {
      await vi.advanceTimersByTimeAsync(500);
      expect(second.told()).toEqual([{ hold: 2 }]);
      second.painter.say({ held: 2 });
      await settle();
      expect(first.told()).toEqual([{ go: 1 }]);
      await vi.advanceTimersByTimeAsync(500);
      expect(first.told()).toEqual([{ hold: 1 }]);
      first.painter.say({ held: 1 });
      await settle();
      expect(second.told()).toEqual([{ go: 2 }]);
    }
    expect(first.task.cancel).not.toHaveBeenCalled();
    // The second one works alone from here on, and ends after 30 seconds of its own.
    await vi.advanceTimersByTimeAsync(500);
    second.painter.say({ held: 2 });
    await settle();
    first.task.finish();
    expect((await first.drawing).complete).toBe(true);
    await vi.advanceTimersByTimeAsync(3500);
    expect(second.painter.asked).toContainEqual({ go: 2 });
    const { task } = pdfjs.renders[2];
    expect(task.cancel).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(2000);
    expect(task.cancel).toHaveBeenCalled();
    expect((await second.drawing).complete).toBe(false);
  });

  it('gives a page its 30 seconds, whenever the turns of others end', async () => {
    const { first, second } = await rivals();
    let works = true;
    let worked = 0;
    // They stop a little after they are asked to.
    for (const { painter } of [first, second]) {
      const post = painter.postMessage;
      painter.postMessage = function (data) {
        post.call(this, data);
        if (data.go && painter === first.painter) works = true;
        if (!data.hold) return;
        setTimeout(() => {
          if (painter === first.painter) works = false;
          painter.say({ held: data.hold });
        }, 200);
      };
    }
    pdfjs.renders.at(-1).task.cancel = vi.fn();
    for (; !first.task.cancel.mock.calls.length && worked < 40_000; worked += works ? 50 : 0) await vi.advanceTimersByTimeAsync(50);
    expect(Math.abs(worked - 30_000)).toBeLessThan(1000);
    await first.drawing.catch(() => {});
    pdfjs.renders.at(-1).task.finish();
  });

  it('shows what there is of a page that others keep waiting for two minutes', async () => {
    const { first, second } = await rivals();
    first.task.frame();
    await vi.advanceTimersByTimeAsync(500);
    first.painter.say({ held: 1 });
    await settle();
    // The other one never ends, nor stops.
    const other = pdfjs.renders.at(-1).task;
    other.cancel = vi.fn();
    await vi.advanceTimersByTimeAsync(118_000);
    expect(other.cancel).toHaveBeenCalled();
    expect(first.task.cancel).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(2000);
    expect((await first.drawing).complete).toBe(false);
    expect(second.painter.terminate).not.toHaveBeenCalled();
    // So that the line is empty for the next test.
    other.finish();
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

describe('leaves nothing behind', () => {
  /** Listeners for `abort` that are still there, of the document and its pages. */
  let listeners;
  beforeEach(() => {
    listeners = new Set();
    const { addEventListener, removeEventListener } = AbortSignal.prototype;
    vi.spyOn(AbortSignal.prototype, 'addEventListener').mockImplementation(function (type, f, options) {
      if (watched.some(({ signal }) => signal === this) && !(options?.once && this.aborted)) listeners.add(f);
      if (options?.once) addEventListener.call(this, type, () => listeners.delete(f), options);
      return addEventListener.call(this, type, f, options);
    });
    vi.spyOn(AbortSignal.prototype, 'removeEventListener').mockImplementation(function (type, f, options) {
      listeners.delete(f);
      return removeEventListener.call(this, type, f, options);
    });
    watched = [leaving];
  });
  /** The document, and then its pages. */
  let watched;
  const aPage = () => {
    const page = new AbortController();
    watched.push(page);
    return page.signal;
  };
  /** Whatever was begun has ended. */
  const nothingLeft = async () => {
    await vi.advanceTimersByTimeAsync(50);
    expect(pdfjs.streams.filter((stream) => !stream.ended)).toEqual([]);
    expect(broke.last?.waiting ?? 0).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  };
  const closed = async () => {
    await nothingLeft();
    expect(pdfjs.layers).toBe(0);
    expect(pdfjs.renders.every(({ params, task }) => !params.canvas.width && task.cancel.mock.calls.length)).toBe(true);
    expect(file.asked.aborted || file.close.mock.calls.length).toBeTruthy();
    expect(pdfjs.workers.every((worker) => worker.terminate.mock.calls.length)).toBe(true);
    expect([...listeners]).toEqual([]);
    expect([...pdfjs.pending]).toEqual([]);
    expect(pdfjs.readers.every((worker) => worker.destroy.mock.calls.length)).toBe(true);
  };
  const words = [[{ str: 'so far' }]];
  const stages = {
    'its file is on its way': () => (file.arrives = new Promise(() => {}), void open().catch(() => {})),
    'its workers start': () => (pdfjs.silent = ['reader', 'painter'], void open().catch(() => {})),
    'PDF.js reads it': () => (pdfjs.opening = new Promise(() => {}), void open().catch(() => {})),
    'nobody does anything': () => open(),
    'a page is drawn': async () => (await open(), drawPage(aPage())),
    'a page is drawn, and the next one waits': async () => {
      await open();
      for (const index of [0, 1]) (await opened.page(index)).draw(SIZE, () => index, aPage()).catch(() => {});
      await settle();
    },
    'the text of a page is read': async () => {
      Object.assign(pdfjs, { text: words, endless: true });
      await open();
      (await opened.page(0)).text(document.createElement('div'), aPage()).catch(() => {});
      await settle();
      expect(pdfjs.streams).toHaveLength(1);
    },
    'the text of a page is laid out': async () => {
      pdfjs.text = [Array.from({ length: 1000 }, () => ({ str: 'x'.repeat(50) }))];
      await open();
      (await opened.page(0)).text(document.createElement('div'), aPage()).catch(() => {});
      await settle();
      expect(pdfjs.layers).toBe(1);
    },
    'it is searched': async () => {
      Object.assign(pdfjs, { text: words, endless: true });
      await open();
      opened.textOf(1).catch(() => {});
      await settle();
      expect(pdfjs.streams).toHaveLength(1);
    },
  };

  it.each(Object.keys(stages))('when it is closed while %s', async (stage) => {
    await stages[stage]();
    await settle();
    // As the viewer does: the document first, then its pages.
    leaving.abort();
    for (const each of watched) each.abort();
    await closed();
    // The next document draws at once.
    leaving = new AbortController();
    watched = [leaving];
    Object.assign(pdfjs, { silent: [], opening: null, endless: false, text: [], renders: [] });
    file.arrives = null;
    await open();
    await drawPage();
    expect(pdfjs.renders).toHaveLength(1);
  });

  it.each(Object.keys(stages).slice(2))('when a worker breaks while %s', async (stage) => {
    await stages[stage]();
    await settle();
    pdfjs.workers[0].dispatchEvent(new Event('error'));
    await settle();
    for (const page of watched.slice(1)) page.abort();
    await closed();
  });

  it('of a text that it has read', async () => {
    pdfjs.text = words;
    await open();
    await opened.textOf(1);
    const text = (await opened.page(0)).text(document.createElement('div'), aPage());
    await vi.advanceTimersByTimeAsync(50);
    await text;
    // What closing would end is what the document still holds.
    leaving.abort();
    await closed();
    expect(pdfjs.streams).toEqual(Array(2).fill({ ended: true, canceled: false }));
  });

  it('when the page is left before its text is read', async () => {
    Object.assign(pdfjs, { text: words, endless: true });
    await open();
    const text = (await opened.page(0)).text(document.createElement('div'), AbortSignal.abort());
    await expect(text).rejects.toMatchObject({ name: 'AbortError' });
    expect(pdfjs.streams).toHaveLength(1);
    await nothingLeft();
  });

  it('when only the page is left whose text is read', async () => {
    Object.assign(pdfjs, { text: words, endless: true });
    await open();
    const page = new AbortController();
    const text = (await opened.page(0)).text(document.createElement('div'), page.signal);
    text.catch(() => {});
    await settle();
    page.abort();
    await expect(text).rejects.toMatchObject({ name: 'AbortError' });
    await nothingLeft();
    expect(pdfjs.workers.some((worker) => worker.terminate.mock.calls.length)).toBe(false);
  });

  it('of a question to its workers that it no longer waits for', async () => {
    await open();
    pdfjs.silent = ['painter'];
    const { task } = await drawPage();
    task.frame();
    await vi.advanceTimersByTimeAsync(31_000);
    // It took too long, and is over. Now both workers are asked whether they are there.
    expect(pdfjs.workers[1].asked).toContain('ping');
    expect(broke.last.waiting).toBe(1);
    pdfjs.workers[1].say('pong');
    await nothingLeft();
  });
});
