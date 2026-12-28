// SPDX-License-Identifier: MPL-2.0

// PDF.js, and all that we let it do. The document is untrusted, also when our
// own converter made it. So: no WebAssembly and no eval (our CSP forbids both,
// and it stays that way), no scripts of the document, no forms, no XFA, and
// nothing is loaded but the parts of the file and PDF.js's own files.
//
// Each document has two workers of its own, one that reads and one that draws:
// a page can take minutes to draw, however small the file is, and nobody may
// notice that but the one who waits for it. Without a worker that can draw
// there is no preview. A worker that hangs or runs out of memory takes no other
// document with it, and is ended.
//
// This module is large. Import it only dynamically, when a preview is in view.
import { AnnotationMode, getDocument, GlobalWorkerOptions, PDFDataRangeTransport, PDFWorker, RenderingCancelledException, TextLayer, VerbosityLevel } from 'pdfjs-dist/legacy/build/pdf.min.mjs';
import { safeHref } from '../lib/markdown.js';
import { answerFor } from './answers.js';
import { createBroken } from './broken.js';
import { COSTLY, createDrawQueue, LARGE } from './drawQueue.js';
import { joinText } from './findText.js';
import { MAX_PIXELS } from './pageLayout.js';
import { createPatience } from './patience.js';
import Painter from './pdfPainter.worker.js?worker';
import Reader from './pdfReader.worker.js?worker';
import { FileProblem, openFile, PART } from './rangeFile.js';

/** Pages beyond this are left to the download. */
export const MAX_PAGES = 1000;
/** Images with more pixels are left out: they would not fit into memory. */
const MAX_IMAGE = { phone: 2 ** 25, desktop: 2 ** 27 };
/** Pieces of text on a page that can be selected, and links that can be followed. */
const MAX_PIECES = 20_000;
const MAX_LINKS = 1000;
/** Characters on a page, and in the pages of a document that were searched. */
const MAX_CHARS = 200_000;
const MAX_KEPT = 20_000_000;
/** Characters and pieces of text that are laid out before the browser gets a turn. */
const PORTION = { chars: 4000, pieces: 200 };
/** How long PDF.js may work on one thing, not counting the time it waits for the server. */
const PATIENCE = 30_000;
/** How long a worker may take to answer after something was stopped. */
const ANSWER = 5000;
/** The same for a page with the turns of others in between: at most four documents are open, and each may work for so long. */
const PATIENCE_IN_ALL = 4 * PATIENCE;
/** PDF.js counts in points, 72 to an inch, and CSS in pixels, 96 to an inch. */
const PIXELS_PER_POINT = 96 / 72;

const FILES = __PDFJS_FILES__;
const device = () => (globalThis.matchMedia('(pointer: coarse)').matches ? 'phone' : 'desktop');
/** The most pixels of one canvas on this device. */
export const maxPixels = () => MAX_PIXELS[device()];

/** Pixels of all canvases that a page has open while it is drawn, its own too: for each page, and for the only one at a time that needs more. */
const ROOM = { phone: [2 ** 23, 2 ** 25], desktop: [2 ** 25, 3 * 2 ** 25] };

/** One line for all documents: each drawing takes a processor and the memory of a page. */
const enqueue = createDrawQueue(() => (device() === 'phone' ? 1 : 2));

const canPaint = () => {
  try {
    return !!new OffscreenCanvas(1, 1).getContext('2d');
  } catch {
    return false;
  }
};

/**
 * The canvases of a document. PDF.js draws in the page itself when its worker
 * does not start or breaks, and says so only in the console. Here it cannot.
 */
class Canvases {
  /** @type {WeakMap<HTMLCanvasElement, { isWorkerRendering: boolean }>} */
  static drawings = new WeakMap();
  getNoAlphaContext(canvas) {
    if (!Canvases.drawings.get(canvas)?.isWorkerRendering) throw new FileProblem('code');
    return canvas.getContext('2d', { alpha: false });
  }
  create() {
    throw new FileProblem('code');
  }
}

/** What went wrong, for the reader. */
function problemOf(e) {
  if (e instanceof FileProblem) return e;
  return new FileProblem(e?.name === 'PasswordException' ? 'password' : 'damaged');
}

/**
 * Open the PDF at `url`, an address of our own API.
 * @param {string} url
 * @param {{ signal: AbortSignal, onproblem: (problem: FileProblem) => void }} opts
 *   `signal` closes it. `onproblem`: it stopped working later, and is closed.
 */
export async function openPdf(url, { signal, onproblem }) {
  if (!canPaint()) throw new FileProblem('browser');
  const broken = createBroken();
  const file = await openFile(url, { signal, onproblem: broken.reject });
  signal.throwIfAborted();

  const patience = createPatience({ resting: () => file.waiting || document.hidden });
  const [reader, painter] = [new Reader(), new Painter()];
  const workers = [reader, painter];
  // What PDF.js asks the painter, it ends itself, and it takes only a real worker there.
  const answers = answerFor(reader);
  for (const each of workers) {
    each.addEventListener('message', patience.check);
    each.addEventListener('error', () => broken.reject(new FileProblem(started ? 'damaged' : 'code')));
  }
  /** The page that is being drawn, one at a time. Both workers say when it costs too much. */
  let current = null;
  /** Pages that the first worker cut short. */
  const lacking = new Set();
  /** Those of them that would have more if other pages were gone. */
  const crowded = new Set();
  /** What to call when a page has to give way to the one in view. @type {Map<number, () => void>} */
  const giveWay = new Map();
  reader.addEventListener('message', ({ data }) => {
    if (data?.reads !== undefined) for (const pages of [lacking, crowded]) pages.delete(data.reads);
    if (data?.lacks !== undefined) lacking.add(data.lacks);
    if (data?.crowded) crowded.add(data.lacks);
    if (data?.yields !== undefined) giveWay.get(data.yields)?.();
  });
  painter.addEventListener('message', ({ data }) => {
    if (data?.lacks !== undefined && data.lacks === current?.number) current.lacks = true;
    if (data?.costly !== undefined && data.costly === current?.number) current.giveUp(COSTLY);
    if (data?.large !== undefined && data.large === current?.number) current.giveUp(LARGE);
    if (data?.held !== undefined && data.held === current?.number) current.held();
  });
  let drawings = 0;
  let started = false;
  let closed = false;
  let task;
  let worker;
  /** What ends each piece of work that has begun. PDF.js keeps what it reads or draws until that is over, also when its workers are gone. @type {Set<() => void>} */
  const running = new Set();
  /**
   * For a piece of work: a signal that ends it when it is no longer wanted
   * (`wanted`), or when the document is closed. Call `over` when it has ended.
   * @param {AbortSignal} [wanted]
   */
  function begin(wanted) {
    const ending = new AbortController();
    const end = () => ending.abort(wanted?.reason ?? new DOMException('The document is closed', 'AbortError'));
    const over = () => {
      running.delete(end);
      wanted?.removeEventListener('abort', end);
    };
    running.add(end);
    wanted?.addEventListener('abort', end);
    if (closed || wanted?.aborted) end();
    return { signal: ending.signal, over };
  }
  function close() {
    if (closed) return;
    closed = true;
    signal.removeEventListener('abort', close);
    file.close();
    // Ends workers that no longer listen, too.
    painter.terminate();
    answers.end();
    broken.reject(new FileProblem('gone'));
    for (const end of running) end();
    // PDF.js hears the answers until it is done.
    Promise.resolve(task?.destroy())
      .catch(() => {})
      .finally(() => worker?.destroy());
    TextLayer.cleanup();
  }
  signal.addEventListener('abort', close, { once: true });

  /**
   * The answer of PDF.js, unless the document broke. `stop` is called when it
   * takes too long, and has to end the work; without it the document is closed.
   */
  async function patiently(answer, stop, limit = PATIENCE, resting) {
    const end = patience.start(limit, () => {
      if (!stop) return broken.reject(new FileProblem('slow'));
      stop();
      // If not, `broken` tells the reader.
      stillThere().catch(() => {});
    }, resting);
    try {
      return await broken.or(answer);
    } finally {
      end();
    }
  }
  /** Both workers answer, or the document is closed. */
  async function stillThere(limit = ANSWER) {
    const answers = workers.map(
      (each) =>
        new Promise((resolve) => {
          each.addEventListener('message', function heard({ data }) {
            if (data !== 'pong') return;
            each.removeEventListener('message', heard);
            resolve();
          });
          each.postMessage('ping');
        }),
    );
    const end = patience.start(limit, () => broken.reject(new FileProblem('slow')));
    await broken.or(Promise.all(answers)).finally(end);
  }

  /** Give PDF.js the file and the workers. */
  function load() {
    worker = PDFWorker.create({ port: answers.port, verbosity: VerbosityLevel.ERRORS });
    const transport = new PDFDataRangeTransport(file.size, file.start, file.start.length === file.size);
    transport.requestDataRange = async (begin, end) => {
      const part = await file.read(begin, end);
      if (part) transport.onDataRange(begin, part);
    };
    transport.abort = file.close;
    GlobalWorkerOptions.rendererPorts = [painter];
    try {
      return getDocument({
        range: transport,
        worker,
        rangeChunkSize: PART,
        // Only the parts of the pages someone looks at.
        disableAutoFetch: true,
        disableStream: true,
        verbosity: VerbosityLevel.ERRORS,
        enableXfa: false,
        useWasm: false,
        enableWebGPU: false,
        // Without it PDF.js asks for canvases in software. WebKit needs half a
        // minute for a drawing then that otherwise takes a second or two.
        enableHWA: true,
        CanvasFactory: Canvases,
        maxImageSize: MAX_IMAGE[device()],
        canvasMaxAreaInBytes: 4 * maxPixels(),
        useWorkerFetch: true,
        cMapUrl: `${FILES}cmaps/`,
        standardFontDataUrl: `${FILES}standard_fonts/`,
        iccUrl: `${FILES}iccs/`,
        wasmUrl: `${FILES}wasm/`,
      });
    } finally {
      GlobalWorkerOptions.rendererPorts = [];
    }
  }

  let pdf;
  let size;
  try {
    // PDF.js itself waits only 5 seconds for the one that draws.
    await stillThere(PATIENCE);
    started = true;
    task = load();
    pdf = await patiently(task.promise);
    size = sizeOf(await patiently(pdf.getPage(1)));
  } catch (e) {
    close();
    throw signal.aborted ? signal.reason : problemOf(e);
  }
  broken.told.then((problem) => {
    if (closed) return;
    close();
    onproblem(problemOf(problem));
  });

  /** @type {Map<number, Promise<import('./findText.js').PageText>>} */
  const texts = new Map();
  let kept = 0;
  /** Page `index` counts from 0. */
  const pageOf = (index) => patiently(pdf.getPage(index + 1));

  return {
    pageCount: pdf.numPages,
    /** The size of the first page. */
    size,

    /** A page: its size, and what draws it. */
    async page(index) {
      const page = await pageOf(index);
      return {
        size: sizeOf(page),
        /** How many pixels one unit of the text layer is at a scale of 1. */
        unit: viewportOf(page).scale,
        /**
         * Draw it, when its turn comes.
         * @param {{ width: number, height: number }} canvasSize in pixels
         * @param {() => number} distance from the reader
         * @param {AbortSignal} signal
         * @param {() => void} [onyield] the page in view needs what this one has: it has to be drawn anew
         * @returns {Promise<{ canvas: HTMLCanvasElement, complete: boolean, crowded: boolean }>} not complete: it took
         *   too long, or cost too much. `crowded`: it may be complete when it is drawn again after other pages left.
         */
        draw: (canvasSize, distance, signal, onyield) =>
          enqueue(
            distance,
            (permit, large) => {
              const number = ++drawings;
              reader.postMessage({ here: index, current: distance() === 0 });
              giveWay.set(index, onyield);
              painter.postMessage({ drawing: number, permit, large, room: ROOM[device()][+large] });
              const { signal: ending, over } = begin(signal);
              const drawing = draw(page, canvasSize, ending);
              /** Others have their turn. */
              let resting = false;
              const mine = (current = { number, lacks: false, giveUp: drawing.giveUp, held() {} });
              const working = patiently(drawing.done, drawing.stop, PATIENCE, () => resting);
              return {
                done: patiently(working, drawing.stop, PATIENCE_IN_ALL)
                  .then(({ canvas, complete }) => ({ canvas, complete: complete && !mine.lacks && !lacking.has(index), crowded: crowded.has(index) }))
                  .finally(() => {
                    over();
                    current = null;
                    painter.postMessage({ ended: number });
                  }),
                hold: () =>
                  new Promise((resolve) => {
                    // Its message has just been counted: `patience.check`.
                    mine.held = () => {
                      resting = true;
                      resolve();
                    };
                    painter.postMessage({ hold: number });
                  }),
                go() {
                  patience.check();
                  resting = false;
                  painter.postMessage({ go: number });
                },
              };
            },
            signal,
            pdf,
          ),
        /** Lay its text into `container`, a portion at a time. `whole`: all of it is there. */
        text(container, wanted) {
          const { signal, over } = begin(wanted);
          const content = contentOf(page, signal);
          // PDF.js keeps canvases to measure text, and gives them back only when no text is being laid out.
          const laid = layText(page, content.done, container, signal).finally(() => closed && TextLayer.cleanup());
          return patiently(laid, content.stop).finally(over);
        },
        links: () => patiently(linksOf(page)),
        /** Give back what drawing took. What is drawn stays, and it can be drawn again. */
        release: () => page.cleanup(),
        /** The page is no longer there: others may use what it had. */
        leave() {
          page.cleanup();
          giveWay.delete(index);
          if (!closed) reader.postMessage({ gone: index });
        },
      };
    },

    /** The text of a page, to search it. */
    textOf(index) {
      if (!texts.has(index)) {
        const text = pageOf(index).then(async (page) => {
          const { signal, over } = begin();
          const content = contentOf(page, signal);
          const { items, chars } = await patiently(content.done, content.stop).finally(over);
          kept += chars;
          if (kept > MAX_KEPT) {
            texts.clear();
            kept = chars;
          }
          return joinText(items);
        });
        texts.set(index, text);
        text.catch(() => texts.delete(index));
      }
      return texts.get(index);
    },

    /** The index of the page that a link within the document leads to, or null. */
    async pageOfLink(target) {
      try {
        const place = typeof target === 'string' ? await patiently(pdf.getDestination(target)) : target;
        const page = place?.[0];
        const index = Number.isInteger(page) ? page : await patiently(pdf.getPageIndex(page));
        return index >= 0 && index < pdf.numPages ? index : null;
      } catch {
        return null;
      }
    },
  };
}

const viewportOf = (page, scale = 1) => page.getViewport({ scale: scale * PIXELS_PER_POINT });
function sizeOf(page) {
  const { width, height } = viewportOf(page);
  // A page without an extent has nothing to show, but must not break the others.
  return { width: Math.max(1, width), height: Math.max(1, height) };
}

/** `Promise.withResolvers`, which Safari has only since 17.4. */
function promised() {
  const it = {};
  it.promise = new Promise((resolve, reject) => Object.assign(it, { resolve, reject }));
  return it;
}

/** Draw a page. `stop` ends it, with what is there by then. `giveUp` ends it with nothing, and a reason: it will be drawn again. */
function draw(page, { width, height }, signal) {
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const { width: full, height: tall } = viewportOf(page);
  const drawing = page.render({
    canvas,
    viewport: viewportOf(page),
    transform: [width / full, 0, 0, height / tall, 0, 0],
    // What people filled in is shown; there is nothing to fill in or send.
    annotationMode: AnnotationMode.ENABLE,
    partialFrames: true,
  });
  Canvases.drawings.set(canvas, drawing);
  let begun = false;
  let stopped = false;
  let givenUp = null;
  drawing.onFrame = () => (begun = true);
  const cancel = () => drawing.cancel();
  if (signal.aborted) cancel();
  else signal.addEventListener('abort', cancel, { once: true });
  const done = drawing.promise
    .then(
      () => ({ canvas, complete: true }),
      (e) => {
        if (stopped && begun && !signal.aborted) return { canvas, complete: false };
        empty(canvas);
        if (signal.aborted) throw signal.reason;
        if (givenUp) throw givenUp;
        throw stopped || e instanceof RenderingCancelledException ? new FileProblem('slow') : e;
      },
    )
    .finally(() => signal.removeEventListener('abort', cancel));
  return {
    done,
    stop() {
      stopped = true;
      cancel();
    },
    giveUp(reason) {
      givenUp = reason;
      cancel();
    },
  };
}

/** Give back the memory of a canvas at once. Safari waits for the garbage collector otherwise, and runs out. */
export function empty(canvas) {
  if (canvas) canvas.width = canvas.height = 0;
}

/** The text of a page, up to a limit: `items` and their `styles`. `stop` ends it, with what is there by then, and `signal` with nothing. */
function contentOf(page, signal) {
  const reader = page.streamTextContent().getReader();
  const content = { items: [], styles: Object.create(null), lang: null, chars: 0, whole: true };
  const enough = promised();
  const stop = () => {
    content.whole = false;
    reader.cancel(new DOMException('Enough text', 'AbortError')).catch(() => {});
    enough.resolve(content);
  };
  const leave = () => {
    enough.reject(signal.reason);
    stop();
  };
  if (signal.aborted) leave();
  else signal.addEventListener('abort', leave, { once: true });
  async function read() {
    for (;;) {
      const { value, done } = await reader.read();
      if (done) return content;
      content.lang ??= value.lang;
      Object.assign(content.styles, value.styles);
      for (const item of value.items) {
        const room = MAX_CHARS - content.chars;
        if (content.items.length >= MAX_PIECES || room <= 0) {
          stop();
          return content;
        }
        content.items.push(item.str?.length > room ? { ...item, str: item.str.slice(0, room) } : item);
        content.chars += Math.min(item.str?.length ?? 0, room);
        if (item.str?.length > room) content.whole = false;
      }
    }
  }
  return { done: Promise.race([read(), enough.promise]), stop };
}

/** `content` as a stream that lets the browser lay out one portion before the next. */
function inPortions({ items, styles, lang }, signal) {
  let next = 0;
  return new ReadableStream(
    {
      async pull(controller) {
        if (next) await new Promise((resolve) => setTimeout(resolve, 10));
        if (signal?.aborted || next >= items.length) return controller.close();
        const from = next;
        for (let chars = 0; next < items.length && next - from < PORTION.pieces && chars < PORTION.chars; next++) chars += items[next].str?.length ?? 0;
        controller.enqueue({ items: items.slice(from, next), styles, lang });
      },
    },
    { highWaterMark: 0 },
  );
}

/** Lay the text over the picture of a page, invisible, so that it can be selected and read aloud. */
async function layText(page, text, container, signal) {
  const content = await text;
  const layer = new TextLayer({ textContentSource: inPortions(content, signal), container, viewport: viewportOf(page) });
  await layer.render();
  return { ...joinText(content.items), pieces: layer.textDivs, whole: content.whole };
}

/**
 * The links of a page: `{ href }` for an address that our own check allows, or
 * `{ target }` for a place in the document, with their place in percent.
 */
async function linksOf(page) {
  const viewport = viewportOf(page);
  const found = [];
  for (const { subtype, url, dest, rect } of await page.getAnnotations()) {
    if (subtype !== 'Link' || found.length === MAX_LINKS) continue;
    // Only whole addresses: a path would be read as one of ours.
    const href = /^(?:https?|mailto):/i.test(url ?? '') ? safeHref(url) : null;
    if (!href && !dest) continue;
    const [[x1, y1], [x2, y2]] = [viewport.convertToViewportPoint(rect[0], rect[1]), viewport.convertToViewportPoint(rect[2], rect[3])];
    const percent = (a, b, of) => [Math.min(a, b), Math.abs(a - b)].map((n) => `${(100 * n) / of}%`);
    const [left, width] = percent(x1, x2, viewport.width);
    const [top, height] = percent(y1, y2, viewport.height);
    found.push({ href, target: href ? null : dest, style: `left: ${left}; top: ${top}; width: ${width}; height: ${height}` });
  }
  return found;
}
