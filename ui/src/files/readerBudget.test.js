// SPDX-License-Identifier: MPL-2.0

import { afterEach, describe, expect, it, vi } from 'vitest';
import { connection, openReal, pdf } from './pdfForTests.js';
import { createTurns, limitPages, LIMITS, roomFor, shrink } from './readerBudget.js';

// PDF.js takes as long as it takes on a busy computer.
vi.setConfig({ testTimeout: 60_000 });
const poll = (what) => expect.poll(what, { timeout: 50_000 });

describe('with the real PDF.js', () => {
  let task;
  afterEach(() => task?.destroy());
  async function open(contents, limits, image, options) {
    const [page, reader] = connection();
    limitPages(reader, { ...LIMITS, ...limits });
    task = openReal(pdf(contents, image), [page, reader], options);
    const doc = await task.promise;
    const signs = (sign) => () => reader.sent.filter((m) => sign in m).map((m) => m[sign]);
    return { doc, tell: (message) => page.postMessage(message), lacks: signs('lacks'), sent: () => reader.sent };
  }
  const LINE = (n) => Array.from({ length: n }, (_, i) => `${i} 0 m 9 9 l S`).join('\n');

  it('counts the orders of each page for itself, also of two at a time', async () => {
    const { doc, lacks, sent } = await open([LINE(1500), LINE(1500), LINE(9000)], { orders: 2000 });
    const [first, second] = await Promise.all([1, 2].map(async (n) => (await doc.getPage(n)).getOperatorList()));
    expect([first, second].map((list) => list.fnArray.length > 1400)).toEqual([true, true]);
    expect(lacks()).toEqual([]);
    // It ends there, and does not fail: what is there can be drawn.
    const third = await (await doc.getPage(3)).getOperatorList();
    expect(third.lastChunk).toBe(true);
    expect(third.fnArray.length).toBeLessThanOrEqual(2000);
    expect(lacks()).toEqual([2]);
    // Once: PDF.js would take what follows for another page.
    expect(sent().filter((m) => m.chunk?.lastChunk)).toHaveLength(3);
  });

  describe('all pages that exist at the same time', () => {
    const read = async (doc, index) => {
      const page = await doc.getPage(index + 1);
      const { fnArray } = await page.getOperatorList();
      page.cleanup();
      return fnArray.length;
    };

    it('share twice of what one may have, and those that leave give it back', async () => {
      const { doc, tell, lacks } = await open(Array(8).fill(LINE(1500)), { orders: 2000 });
      const all = [];
      for (let i = 0; i < 8; i++) all.push(await read(doc, i));
      expect(all[0]).toBeGreaterThan(1400);
      expect(all[1]).toBe(all[0]);
      expect(all.reduce((a, b) => a + b)).toBeLessThanOrEqual(4000);
      expect(all[7]).toBe(0);
      expect(lacks()).toEqual([2, 3, 4, 5, 6, 7]);
      // A page that is read again, for another size, does not pay twice.
      for (let i = 0; i < 4; i++) expect(await read(doc, 0)).toBe(all[0]);
      tell({ gone: 0 });
      tell({ gone: 2 });
      expect(await read(doc, 7)).toBe(all[0]);
      expect(lacks()).toHaveLength(6);
    });

    it('share the points of their paths and the pixels of their images, too', async () => {
      const line = `0 0 m ${'1 1 l 9 9 l '.repeat(200)} S`;
      const paths = await open(Array(4).fill(line), { pathBytes: 6000 });
      for (let i = 0; i < 4; i++) await read(paths.doc, i);
      expect(paths.lacks()).toEqual([2, 3]);
      await task.destroy();
      const images = await open(Array(4).fill('/I Do'), { pixels: 500 }, [20, 20, 1]);
      for (let i = 0; i < 4; i++) await read(images.doc, i);
      await poll(images.lacks).toEqual([2, 3]);
    });
  });

  it('counts the points of a path, of which one order can have any number', async () => {
    const { doc, lacks } = await open([`0 0 m ${'1 1 l 9 9 l '.repeat(2000)} S`], { pathBytes: 10_000 });
    expect((await (await doc.getPage(1)).getOperatorList()).fnArray).toHaveLength(0);
    expect(lacks()).toEqual([0]);
  });

  it('leaves out images with too many pixels, and goes on', async () => {
    const { doc, lacks, sent } = await open(['10 0 0 10 0 0 cm /I Do'], { pixels: 100 }, [20, 20]);
    await (await doc.getPage(1)).getOperatorList();
    expect(lacks()).toEqual([0]);
    const images = sent().filter((m) => m.action === 'obj');
    expect(images).toHaveLength(1);
    expect(images[0].data).toEqual([expect.any(String), expect.anything(), 'Image', null]);
  });

  it('charges an image that pages share to the page being read, and never leaves it out', async () => {
    // Slides with a picture on two of them each: 400 pixels each.
    const { doc, lacks, sent } = await open(Array(20).fill('10 0 0 10 0 0 cm /I Do'), { pixels: 300 }, [20, 20, 2]);
    for (let n = 1; n <= 20; n++) await (await doc.getPage(n)).getOperatorList();
    const shared = sent().filter((m) => m.action === 'commonobj' && m.data[1] === 'Image');
    expect(shared).toHaveLength(10);
    expect(shared.every((m) => m.data[2]?.width === 20)).toBe(true);
    // The first page of each two still has it for itself, and that one is too much here.
    expect(lacks()).toEqual([0, 2, 4, 6, 8, 10, 12, 14, 16, 18]);
  });

  it('lets the page that brings a shared image pay for it', async () => {
    const own = `BI /W 110 /H 100 /CS /RGB /BPC 8 ID ${'x'.repeat(33_000)} EI`;
    const { doc, lacks } = await open(['/I Do', `/I Do ${own}`], { pixels: 11_200 }, [20, 20]);
    for (const n of [1, 2]) await (await doc.getPage(n)).getOperatorList();
    await poll(lacks).toEqual([1]);
  });

  it('lets each image wait for its turn', async () => {
    const { doc, lacks, sent } = await open(['10 0 0 10 0 0 cm /I Do'], {}, [20, 20]);
    const asked = [];
    const { imageTurn } = globalThis;
    globalThis.imageTurn = (id, dict) => (asked.push([id, dict.get('Width')]), false);
    await (await doc.getPage(1)).getOperatorList();
    globalThis.imageTurn = imageTurn;
    const [image] = sent().filter((m) => m.action === 'obj');
    expect(asked).toEqual([[image.data[0], 20]]);
    expect(image.data[3]).toBeNull();
    // Too large, or damaged: the page is not all there.
    expect(lacks()).toEqual([0]);
  });

  it('knows of an image that PDF.js leaves out by itself', async () => {
    const { doc, lacks } = await open(['/I Do', '0 0 m 9 9 l S'], {}, [20, 20], { maxImageSize: 100 });
    for (const n of [1, 2]) await (await doc.getPage(n)).getOperatorList();
    await poll(lacks).toEqual([0]);
  });

  it('tells each page of a shared image that is missing', async () => {
    const { doc, lacks } = await open(Array(4).fill('/I Do'), {}, [20, 20]);
    const { imageTurn } = globalThis;
    globalThis.imageTurn = async () => false;
    for (const n of [1, 2, 3, 4]) await (await doc.getPage(n)).getOperatorList();
    globalThis.imageTurn = imageTurn;
    await poll(lacks).toEqual([0, 1, 2, 3]);
  });

  it('tells each page of a shared image that is damaged, also when PDF.js asks no more for it', async () => {
    const { doc, lacks } = await open(Array(6).fill('/I Do'), {}, [20, 20, 6, true]);
    for (let n = 1; n <= 6; n++) {
      await (await doc.getPage(n)).getOperatorList();
      await poll(lacks).toHaveLength(n);
    }
    expect(lacks()).toEqual([0, 1, 2, 3, 4, 5]);
  });

  it('charges a page for its own images, also when another was asked for since', async () => {
    const { doc, lacks } = await open(['/I Do', '0 0 m 9 9 l S'], { pixels: 100 }, [20, 20]);
    const { imageTurn } = globalThis;
    const asked = Promise.withResolvers();
    const other = Promise.withResolvers();
    globalThis.imageTurn = async (...image) => (asked.resolve(), await other.promise, imageTurn(...image));
    const first = (await doc.getPage(1)).getOperatorList();
    await asked.promise;
    await (await doc.getPage(2)).getOperatorList();
    other.resolve();
    await first;
    globalThis.imageTurn = imageTurn;
    await poll(lacks).toEqual([0]);
  });

  it('leaves out the images of a font when there are too many, of which PDF.js has no limit', async () => {
    const { doc, lacks, sent } = await open(['BT /T 9 Tf (a) Tj ET'], { pixels: 100 }, [20, 20]);
    await (await doc.getPage(1)).getOperatorList();
    await poll(lacks).toEqual([0]);
    expect(sent().filter((m) => m.action === 'commonobj' && m.data[1] === 'Image').map((m) => m.data[2])).toEqual([null]);
  });

  it('gives the turn to the next when an image is on its way', async () => {
    const { doc, sent } = await open(Array(3).fill('10 0 0 10 0 0 cm /I Do'), { together: 1 }, [20, 20, 1], { maxImageSize: 500 });
    await Promise.all([1, 2, 3].map(async (n) => (await doc.getPage(n)).getOperatorList()));
    const images = () => sent().filter((m) => m.action === 'obj');
    await poll(() => images().length).toBe(3);
    expect(images().every((m) => m.data[3].width === 20)).toBe(true);
    // The size of a mask counts too, and PDF.js does not look at that.
    const dict = (w, more) => ({ get: (...names) => ({ W: w, H: w, ...more })[names[0]] });
    expect(await globalThis.imageTurn('x', dict(1, { SMask: { dict: dict(30) } }))).toBe(false);
  });

  it('makes an image smaller before it goes out', async () => {
    const { doc, sent } = await open(['10 0 0 10 0 0 cm /I Do'], { share: 0 }, [300, 300]);
    await (await doc.getPage(1)).getOperatorList();
    const [image] = sent().filter((m) => m.action === 'obj').map((m) => m.data[3]);
    expect([image.width, image.height, image.data.length]).toEqual([150, 150, 150 * 150 * 3]);
  });

  it('knows an image when it sees one', async () => {
    const { doc, sent } = await open(['10 0 0 10 0 0 cm /I Do'], {}, [20, 20]);
    await (await doc.getPage(1)).getOperatorList();
    const [image] = sent().filter((m) => m.action === 'obj').map((m) => m.data[3]);
    expect([image.width, image.height, image.kind]).toEqual([20, 20, 2]);
  });
});

describe('images', () => {
  it('get what is left, the first the most', () => {
    // As docs/ARCHITECTURE.md says.
    expect(LIMITS).toMatchObject({ orders: 500_000, pathBytes: 32 * 2 ** 20, pixels: 64 * 2 ** 20 });
    let used = 0;
    const sizes = Array.from({ length: 40 }, () => {
      const size = Math.min(roomFor(used), 16e6);
      used += size;
      return size;
    });
    expect(sizes[0]).toBe(16e6);
    expect(sizes.at(-1)).toBe(2 ** 18);
    expect(used).toBeLessThan(LIMITS.pixels);
    // A map of 800 tiles, too, each as it is.
    used = 0;
    for (let i = 0; i < 800; i++) used += Math.min(roomFor(used), 2 ** 16);
    expect(used).toBe(800 * 2 ** 16);
    expect(roomFor(1.9 * 2 ** 25)).toBe(2 ** 16);
  });

  it('take turns when they are large', async () => {
    const turns = createTurns(100, 105);
    const dict = (w, h, more = {}) => ({ get: (...names) => ({ W: w, H: h, ...more })[names[0]] });
    const took = [];
    const take = (id, ...size) => turns.take(id, dict(...size)).then((may) => took.push([id, may]));
    take('a', 8, 8);
    take('b', 6, 6);
    take('c', 1, 1, { SMask: { dict: dict(9, 9) } });
    take('alone', 105, 1);
    take('huge', 11, 10);
    take('mask', 1, 1, { Mask: { dict: dict(1e4, 1e4) } });
    await new Promise((resolve) => setTimeout(resolve));
    expect(took.sort()).toEqual([['a', true], ['b', true], ['huge', false], ['mask', false]]);
    turns.done('a');
    turns.done('a');
    await Promise.resolve();
    expect(took).toHaveLength(4);
    turns.done('b');
    await new Promise((resolve) => setTimeout(resolve));
    expect(took.at(-1)).toEqual(['c', true]);
    turns.done('c');
    await new Promise((resolve) => setTimeout(resolve));
    expect(took.at(-1)).toEqual(['alone', true]);
    turns.done('alone');
    // All is given back.
    take('x', 7, 7);
    take('y', 7, 7);
    await new Promise((resolve) => setTimeout(resolve));
    expect(took.slice(-2)).toEqual([['x', true], ['y', true]]);
  });

  it('are made smaller by averages', () => {
    const rgb = { width: 4, height: 2, kind: 2, data: Uint8ClampedArray.from([0, 0, 0, 100, 0, 0, 9, 9, 9, 9, 9, 9, 0, 0, 0, 100, 0, 0, 9, 9, 9, 9, 9, 9]) };
    expect(shrink(rgb, 100)).toBe(rgb);
    expect(shrink({ ...rgb }, 2)).toMatchObject({ width: 2, height: 1, kind: 2, dataLen: 6, data: Uint8ClampedArray.from([50, 0, 0, 9, 9, 9]) });
    const alpha = { width: 2, height: 2, kind: 3, data: Uint8ClampedArray.from([8, 8, 8, 0, 8, 8, 8, 0, 8, 8, 8, 200, 8, 8, 8, 200]) };
    expect([...shrink(alpha, 1).data]).toEqual([8, 8, 8, 100]);
    // One bit for a pixel, and whole bytes for a row.
    const scan = { width: 4, height: 2, kind: 1, data: Uint8Array.from([0b11000000, 0b11000000]) };
    expect(shrink(scan, 2)).toMatchObject({ width: 2, height: 1, kind: 2, data: Uint8ClampedArray.from([255, 255, 255, 0, 0, 0]) });
    const unknown = { width: 9, height: 9, data: new Uint8Array(9) };
    expect(shrink(unknown, 1)).toBe(unknown);
    // The large one is given back at once.
    vi.stubGlobal('OffscreenCanvas', class { getContext() { return { drawImage() {} }; } transferToImageBitmap() { return 'small'; } });
    const bitmap = { close: vi.fn() };
    expect(shrink({ width: 4, height: 4, bitmap }, 4)).toMatchObject({ width: 2, height: 2, bitmap: 'small', dataLen: 16 });
    expect(bitmap.close).toHaveBeenCalled();
    vi.unstubAllGlobals();
  });
});
