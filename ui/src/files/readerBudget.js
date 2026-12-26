// SPDX-License-Identifier: MPL-2.0

// What a page may cost, counted where it arises: in the worker that reads. All
// that PDF.js finds on a page goes out through `postMessage`, and what does not
// go out costs the page people work in nothing. PDF.js has no such limits, and
// its messages are no public interface: readerBudget.test.js runs the real one.

export const LIMITS = {
  /** Orders to draw something, and the bytes of the paths in them. Some millions would end the tab. */
  orders: 1_000_000,
  pathBytes: 2 ** 25,
  /** Pixels of all images together. */
  pixels: 2 ** 26,
};
/** The images of a page share this. One alone has all it needs; of many, each is small on the page. */
const SHARE = 2 ** 25;
/** No image gets smaller than this: 512 by 512. */
const SMALLEST = 2 ** 18;
/** In PDF.js: a message that carries a part of a stream, and the kinds of image data. */
const ENQUEUE = 4;
const [GRAY_1BPP, RGB, RGBA] = [1, 2, 3];

/** How many pixels an image may have when the page already has `used`. */
export const roomFor = (used) => Math.max((SHARE - used) / 2, SMALLEST);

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
    return { ...image, width: w, height: h, bitmap: canvas.transferToImageBitmap() };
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
  return { ...image, width: w, height: h, data: small, dataLen: small.length, kind: kind === RGBA ? RGBA : RGB };
}

const bytesOf = (args) => {
  let bytes = 0;
  // The arguments of a path: [what to do with it, [its points], its extent].
  for (const each of args) if (Array.isArray(each?.[1])) for (const points of each[1]) bytes += points?.byteLength ?? 0;
  return bytes;
};

/**
 * Keep the pages that `port` sends within `limits`. A page with too many orders
 * is reported once, as `{ over: pageIndex }`, and nothing more of it goes out.
 * One with too many images goes on without them: `{ lacks: pageIndex }`.
 */
export function limitPages(port, limits = LIMITS) {
  /** What each page has cost since it was asked for, by the names PDF.js has for it. */
  const pages = new Map();
  const streams = new Map();
  const fresh = (index) => ({ index, orders: 0, pathBytes: 0, pixels: 0, over: false, lacks: false });
  // Images that several pages use, or a font.
  const shared = fresh(null);

  port.addEventListener('message', ({ data }) => {
    if (data?.action !== 'GetOperatorList') return;
    const page = fresh(data.data.pageIndex);
    pages.set(data.data.pageProxyId, page);
    streams.set(data.streamId, page);
  });

  const send = port.postMessage.bind(port);
  /** Whether `page` can pay for it; if not, `sign` says so once. */
  const pays = (page, what, cost, sign) => {
    page[what] += cost;
    if (page[what] <= limits[what]) return true;
    if (!page[sign] && page.index !== null) send({ [sign]: page.index });
    page[sign] = true;
    return false;
  };

  port.postMessage = (message, transfer) => {
    const { action, data, stream, streamId, chunk } = message ?? {};
    if (stream === ENQUEUE && chunk?.fnArray) {
      const page = streams.get(streamId);
      if (page) {
        pays(page, 'orders', chunk.fnArray.length, 'over');
        pays(page, 'pathBytes', bytesOf(chunk.argsArray), 'over');
        if (page.over) return;
        if (chunk.lastChunk) streams.delete(streamId);
      }
    } else if ((action === 'obj' || action === 'commonobj') && data.at(-2) === 'Image' && data.at(-1)) {
      const page = action === 'obj' ? (pages.get(data[1]) ?? shared) : shared;
      const image = shrink(data.at(-1), roomFor(page.pixels));
      if (!pays(page, 'pixels', image.width * image.height, 'lacks')) return send({ ...message, data: data.with(-1, null) });
      return send({ ...message, data: data.with(-1, image) }, [image.bitmap ?? image.data.buffer]);
    }
    return send(message, transfer);
  };
}
