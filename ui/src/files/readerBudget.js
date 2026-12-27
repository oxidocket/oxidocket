// SPDX-License-Identifier: MPL-2.0

// What a page may cost, counted where it arises: in the worker that reads. All
// that PDF.js finds on a page goes out through `postMessage`, and what does not
// go out costs the page people work in nothing. PDF.js has no such limits, and
// its messages are no public interface: readerBudget.test.js runs the real one.

/** All pages of a document that exist at the same time have this many times what one may cost. */
const ALL = 2;

export const LIMITS = {
  /** Orders to draw something, and the bytes of the paths in them. A browser takes 1 to 4 KB for an order. The largest real map we had needs 208,000. */
  orders: 500_000,
  pathBytes: 2 ** 25,
  /** Pixels of all images together. */
  pixels: 2 ** 26,
  /** Its images share this. One alone has all it needs; of many, each is small on the page. */
  share: 2 ** 25,
  /** Pixels of images that are unpacked at the same time, unless it is only one. */
  together: 2 ** 25,
};
/** No image gets smaller than this: 512 by 512, and 256 by 256 when there are many. */
const SMALL = 2 ** 18;
const SMALLEST = 2 ** 16;
/** In PDF.js: what happens to a stream. `CANCEL` comes from the page, and the others go there. And the kinds of image data. */
const [CANCEL, CANCEL_COMPLETE, CLOSE, ENQUEUE, ERROR] = [1, 2, 3, 4, 5];
const [GRAY_1BPP, RGB, RGBA] = [1, 2, 3];

/** How many pixels an image may have when the page already has `used`. */
export const roomFor = (used, share = LIMITS.share) => Math.max((share - used) / 2, used < 1.5 * share ? SMALL : SMALLEST);

/** An image with at most `most` pixels: each is the average of a square. */
export function shrink(image, most) {
  const { width, height, bitmap, data, kind } = image;
  if (width * height <= most) return image;
  const step = Math.ceil(Math.sqrt((width * height) / most));
  const [w, h] = [Math.ceil(width / step), Math.ceil(height / step)];
  if (bitmap) {
    const canvas = new OffscreenCanvas(w, h);
    const context = canvas.getContext('2d');
    context.imageSmoothingQuality = 'high';
    context.drawImage(bitmap, 0, 0, w, h);
    bitmap.close();
    return Object.assign(image, { width: w, height: h, dataLen: w * h * 4, bitmap: canvas.transferToImageBitmap() });
  }
  if (![GRAY_1BPP, RGB, RGBA].includes(kind)) return image;
  const parts = kind === RGBA ? 4 : 3;
  const row = (width + 7) >> 3;
  const small = new Uint8ClampedArray(w * h * parts);
  const sums = new Float64Array(parts);
  for (let y = 0, to = 0; y < h; y++) {
    const bottom = Math.min((y + 1) * step, height);
    for (let x = 0; x < w; x++, to += parts) {
      const right = Math.min((x + 1) * step, width);
      sums.fill(0);
      for (let j = y * step; j < bottom; j++) {
        for (let i = x * step; i < right; i++) {
          if (kind === GRAY_1BPP) sums[0] += (data[j * row + (i >> 3)] >> (7 - (i & 7))) & 1 ? 255 : 0;
          else for (let p = 0, from = (j * width + i) * parts; p < parts; p++) sums[p] += data[from + p];
        }
      }
      const count = (bottom - y * step) * (right - x * step);
      for (let p = 0; p < parts; p++) small[to + p] = sums[kind === GRAY_1BPP ? 0 : p] / count;
    }
  }
  // The same object: PDF.js keeps it for other pages.
  return Object.assign(image, { width: w, height: h, data: small, dataLen: small.length, kind: kind === RGBA ? RGBA : RGB });
}

/**
 * Unpacked, one image can take half a gigabyte. So those that are unpacked at
 * the same time have no more than `together` pixels, or there is only one, and
 * that has no more than `most`.
 */
export function createTurns(together, most = 2 ** 27) {
  const waiting = [];
  /** @type {Map<string, number>} */
  const busy = new Map();
  let used = 0;
  const next = () => {
    while (waiting.length && (!busy.size || used + waiting[0].pixels <= together)) {
      const { id, pixels, resolve } = waiting.shift();
      busy.set(id, pixels);
      used += pixels;
      resolve(true);
    }
  };
  const pixelsOf = (dict) => (dict?.get('W', 'Width') ?? 0) * (dict?.get('H', 'Height') ?? 0);
  return {
    limit: (pixels) => (most = pixels > 0 ? pixels : most),
    /** Called by PDF.js, see vite-pdfjs.js. @returns {Promise<boolean>} false: it is too large */
    async take(id, dict) {
      // It is unpacked in the size of its mask, if that is larger.
      const pixels = Math.max(...[dict, dict.get('SMask')?.dict, dict.get('Mask')?.dict].map(pixelsOf));
      if (!(pixels <= most)) return false;
      return new Promise((resolve) => {
        waiting.push({ id, pixels, resolve });
        next();
      });
    },
    done(id) {
      used -= busy.get(id) ?? 0;
      if (busy.delete(id)) next();
    },
  };
}

const bytesOf = (args) => {
  let bytes = 0;
  // The arguments of a path: [what to do with it, [its points], its extent].
  for (const each of args) if (Array.isArray(each?.[1])) for (const points of each[1]) bytes += points?.byteLength ?? 0;
  return bytes;
};

/**
 * Keep the pages that `port` sends within `limits`. A page that goes over ends
 * there, or goes on without its last images, and is reported once, as
 * `{ lacks: pageIndex, crowded }`. `crowded`: it is the other pages that left
 * too little. `{ reads: pageIndex }` says that a page is read anew.
 * The viewer says `{ here: pageIndex, current }` and `{ gone: pageIndex }`: a
 * page costs memory for as long as it is there, also when it is drawn. The
 * `current` one has all that one page may have. If others have it, they give
 * way, the farthest first: `{ yields: pageIndex }`.
 */
export function limitPages(port, limits = LIMITS) {
  const turns = createTurns(limits.together);
  globalThis.imageTurn = turns.take;
  /** Images of several pages that are not there. */
  const missing = new Set();
  /** What each page has cost since it was asked for, by the names PDF.js has for it. */
  const pages = new Map();
  /** The same by index: a page that is read again does not pay twice. */
  const held = new Map();
  /** The index of the page in view, if it is the one that is read, or -1. */
  let current = -1;
  const streams = new Map();
  /** Streams that we ended ourselves. */
  const cut = new Set();
  const over = (streamId) => {
    const page = streams.get(streamId);
    if (page) page.reading = false;
    streams.delete(streamId);
  };
  const fresh = (index) => ({ index, orders: 0, pathBytes: 0, pixels: 0, reading: index !== null, gone: false, lacks: false });
  // It pays for what has no page in its message: images of several pages, or of a font.
  let latest = fresh(null);

  port.addEventListener('message', ({ data }) => {
    if (data?.action === 'GetDocRequest') turns.limit(data.data.evaluatorOptions?.maxImageSize);
    if (data?.here !== undefined) {
      current = data.current ? data.here : -1;
      if (held.has(data.here)) held.get(data.here).gone = false;
    }
    if (held.has(data?.gone)) held.get(data.gone).gone = true;
    if (data?.stream === CANCEL) over(data.streamId);
    if (data?.action !== 'GetOperatorList') return;
    const page = fresh(data.data.pageIndex);
    latest = page;
    pages.set(data.data.pageProxyId, page);
    streams.set(data.streamId, page);
    held.set(page.index, page);
    send({ reads: page.index });
  });

  const send = port.postMessage.bind(port);
  const incomplete = (page, crowded = false) => {
    if (!page.lacks && page.index !== null) send({ lacks: page.index, crowded });
    page.lacks = true;
  };
  // Called by PDF.js for an image over its `maxImageSize`, which it leaves out.
  globalThis.imageRemoved = () => incomplete(latest);
  /** Whether `page` can pay for it. */
  const pays = (page, what, cost) => {
    const own = page[what] + cost <= limits[what];
    const others = [...held.values()].filter((each) => each !== page && each[what] && (!each.gone || each.reading));
    let all = others.reduce((sum, each) => sum + each[what], page[what] + cost);
    if (own && page.index === current) {
      others.sort((a, b) => Math.abs(a.index - current) - Math.abs(b.index - current));
      while (all > ALL * limits[what] && others.length) {
        const far = others.pop();
        all -= far[what];
        far.gone = true;
        send({ yields: far.index });
      }
    }
    if (own && all <= ALL * limits[what]) {
      page[what] += cost;
      return true;
    }
    incomplete(page, own);
    return false;
  };

  /**
   * End a stream for both sides. PDF.js would wait here until the page has taken
   * what is not sent any more, and keep all that it has read until the document
   * is closed. `message`: one of the stream.
   */
  function cutShort({ sourceName, targetName, streamId }) {
    over(streamId);
    cut.add(streamId);
    send({ sourceName, targetName, stream: CLOSE, streamId });
    // Once it waits for that, or is at the end of the page and needs no telling.
    setTimeout(() => {
      const reason = Object.assign(new Error('This is enough'), { name: 'AbortException' });
      port.dispatchEvent(new MessageEvent('message', { data: { sourceName: targetName, targetName: sourceName, stream: CANCEL, streamId, reason } }));
    });
  }

  port.postMessage = (message, transfer) => {
    const { action, data, stream, streamId, chunk } = message ?? {};
    // For the page it is over.
    if (cut.has(streamId) && [CANCEL_COMPLETE, CLOSE, ENQUEUE, ERROR].includes(stream)) return;
    if (stream === CLOSE || stream === ERROR) over(streamId);
    if (stream === ENQUEUE && chunk?.fnArray) {
      const page = streams.get(streamId);
      if (page) {
        const [orders, bytes] = [pays(page, 'orders', chunk.fnArray.length), pays(page, 'pathBytes', bytesOf(chunk.argsArray))];
        if (!orders || !bytes) {
          // For PDF.js the page ends here, so that it is drawn up to this place.
          send({ ...message, chunk: { ...chunk, fnArray: [], argsArray: [], length: 0, lastChunk: true } });
          return cutShort(message);
        }
        if (missing.size && chunk.argsArray.some((args) => missing.has(args?.[0]))) incomplete(page);
        if (chunk.lastChunk) over(streamId);
      }
    } else if ((action === 'obj' || action === 'commonobj') && data.at(-2) === 'Image') {
      turns.done(data[0]);
      const page = action === 'obj' ? (pages.get(data[1]) ?? latest) : latest;
      if (!data.at(-1)) {
        if (action === 'commonobj') missing.add(data[0]);
        incomplete(page);
        return send(message);
      }
      const image = shrink(data.at(-1), roomFor(page.pixels, limits.share));
      // Without an image of several pages, the others would lack it and not know.
      // PDF.js has few of them: ten, or 50 MB. A font can have any number.
      const needed = action === 'commonobj' && !data[0].includes('_type3_');
      if (needed) page.pixels += image.width * image.height;
      else if (!pays(page, 'pixels', image.width * image.height)) return send({ ...message, data: data.with(-1, null) });
      return send({ ...message, data: data.with(-1, image) }, [image.bitmap ?? image.data.buffer]);
    }
    return send(message, transfer);
  };
}
