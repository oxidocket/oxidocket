// SPDX-License-Identifier: MPL-2.0

// PDF.js, and all that we let it do. The document is untrusted, also when our
// own converter made it. So: no WebAssembly and no eval (our CSP forbids both,
// and it stays that way), no scripts of the document, no forms, no XFA, and
// nothing is loaded but the parts of the file and PDF.js's own files. Each
// document has a worker of its own: one that hangs or runs out of memory takes
// no other with it, and ends with it.
//
// This module is large. Import it only dynamically, when a preview is in view.
import { AnnotationMode, getDocument, PDFDataRangeTransport, PDFWorker, RenderingCancelledException, TextLayer, VerbosityLevel } from 'pdfjs-dist/legacy/build/pdf.min.mjs';
import Worker from 'pdfjs-dist/legacy/build/pdf.worker.min.mjs?worker';
import { safeHref } from '../lib/markdown.js';
import { createDrawQueue } from './drawQueue.js';
import { joinText } from './findText.js';
import { MAX_PIXELS } from './pageLayout.js';
import { FileProblem, openFile, PART } from './rangeFile.js';

/** Pages beyond this are left to the download. */
export const MAX_PAGES = 1000;
/** Images with more pixels are left out: they would not fit into the memory of a phone. */
const MAX_IMAGE = 2 ** 27;
/** Pieces of text on a page that can be selected, and links that can be followed. */
const MAX_PIECES = 20_000;
const MAX_LINKS = 1000;
/** How long PDF.js may think, not counting the time it waits for the server. */
const PATIENCE = 30_000;
/** PDF.js counts in points, 72 to an inch, and CSS in pixels, 96 to an inch. */
const PIXELS_PER_POINT = 96 / 72;

const FILES = __PDFJS_FILES__;
const phone = () => globalThis.matchMedia('(pointer: coarse)').matches;
/** The most pixels of one canvas on this device. */
export const maxPixels = () => MAX_PIXELS[phone() ? 'phone' : 'desktop'];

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
  const broken = Promise.withResolvers();
  broken.promise.catch(() => {});
  const file = await openFile(url, { onproblem: broken.reject });
  const port = new Worker();
  port.addEventListener('error', () => broken.reject(new FileProblem('damaged')));
  const worker = PDFWorker.create({ port, verbosity: VerbosityLevel.ERRORS });

  const transport = new PDFDataRangeTransport(file.size, file.start, file.start.length === file.size);
  transport.requestDataRange = async (begin, end) => {
    const part = await file.read(begin, end);
    if (part) transport.onDataRange(begin, part);
  };
  transport.abort = file.close;

  const task = getDocument({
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
    disableWorkerRendering: true,
    maxImageSize: MAX_IMAGE,
    canvasMaxAreaInBytes: 4 * maxPixels(),
    useWorkerFetch: true,
    cMapUrl: `${FILES}cmaps/`,
    standardFontDataUrl: `${FILES}standard_fonts/`,
    iccUrl: `${FILES}iccs/`,
    wasmUrl: `${FILES}wasm/`,
  });

  let closed = false;
  function close() {
    if (closed) return;
    closed = true;
    file.close();
    // Ends a worker that no longer listens, too.
    port.terminate();
    broken.reject(new FileProblem('gone'));
    task.destroy().catch(() => {});
    worker.destroy();
    TextLayer.cleanup();
  }
  signal.addEventListener('abort', close, { once: true });

  /** The answer of PDF.js, unless it takes for ever or the document broke. */
  async function patiently(answer) {
    let thinking = 0;
    const clock = setInterval(() => {
      thinking = file.waiting || document.hidden ? 0 : thinking + 1000;
      if (thinking >= PATIENCE) broken.reject(new FileProblem('slow'));
    }, 1000);
    try {
      return await Promise.race([answer, broken.promise]);
    } finally {
      clearInterval(clock);
    }
  }

  let pdf;
  let size;
  try {
    signal.throwIfAborted();
    pdf = await patiently(task.promise);
    size = sizeOf(await patiently(pdf.getPage(1)));
  } catch (e) {
    close();
    throw signal.aborted ? signal.reason : problemOf(e);
  }
  broken.promise.catch((problem) => {
    if (closed) return;
    close();
    onproblem(problemOf(problem));
  });

  const enqueue = createDrawQueue();
  /** @type {Map<number, Promise<import('./findText.js').PageText>>} */
  const texts = new Map();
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
         * @returns {Promise<HTMLCanvasElement>}
         */
        draw: (canvasSize, distance, signal) => enqueue(distance, () => patiently(draw(page, canvasSize, signal)), signal),
        text: (container) => patiently(layText(page, container)),
        links: () => patiently(linksOf(page)),
        /** Give back what drawing took. */
        release: () => page.cleanup(),
      };
    },

    /** The text of a page, to search it. */
    textOf(index) {
      if (!texts.has(index)) {
        const text = pageOf(index).then(async (page) => joinText((await patiently(contentOf(page))).items));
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

async function draw(page, { width, height }, signal) {
  signal.throwIfAborted();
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
  });
  const cancel = () => drawing.cancel();
  signal.addEventListener('abort', cancel, { once: true });
  try {
    await drawing.promise;
    return canvas;
  } catch (e) {
    empty(canvas);
    throw e instanceof RenderingCancelledException ? signal.reason : e;
  } finally {
    signal.removeEventListener('abort', cancel);
  }
}

/** Give back the memory of a canvas at once. Safari waits for the garbage collector otherwise, and runs out. */
export function empty(canvas) {
  if (canvas) canvas.width = canvas.height = 0;
}

/** The text of a page, up to a limit: `items` and their `styles`. */
async function contentOf(page) {
  const reader = page.streamTextContent().getReader();
  const content = { items: [], styles: Object.create(null), lang: null };
  for (;;) {
    const { value, done } = await reader.read();
    if (done) return content;
    content.lang ??= value.lang;
    Object.assign(content.styles, value.styles);
    for (const item of value.items) content.items.push(item);
    if (content.items.length >= MAX_PIECES) {
      reader.cancel(new DOMException('Enough text', 'AbortError')).catch(() => {});
      content.items.length = MAX_PIECES;
      return content;
    }
  }
}

/** Lay the text over the picture of a page, invisible, so that it can be selected and read aloud. */
async function layText(page, container) {
  const content = await contentOf(page);
  const layer = new TextLayer({ textContentSource: content, container, viewport: viewportOf(page) });
  await layer.render();
  return { ...joinText(content.items), pieces: layer.textDivs };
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
