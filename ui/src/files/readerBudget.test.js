// SPDX-License-Identifier: MPL-2.0

import { WorkerMessageHandler } from 'pdfjs-dist/legacy/build/pdf.worker.mjs';
import { getDocument, PDFWorker, VerbosityLevel } from 'pdfjs-dist/legacy/build/pdf.min.mjs';
import { afterEach, describe, expect, it } from 'vitest';
import { createTurns, limitPages, LIMITS, roomFor, shrink } from './readerBudget.js';

/** Two ends of a connection, as between a page and its worker. */
function connection() {
  const ends = [new EventTarget(), new EventTarget()];
  ends.forEach((end, i) => {
    end.sent = [];
    end.postMessage = (message) => {
      const data = structuredClone(message);
      end.sent.push(data);
      setTimeout(() => ends[1 - i].dispatchEvent(Object.assign(new Event('message'), { data })));
    };
    end.terminate = () => {};
  });
  return ends;
}
/** A PDF of pages with these contents, and an image `/I`: one for all pages, or one for every `each` pages. */
function pdf(contents, [width, height, each = contents.length] = [2, 2]) {
  const images = Math.ceil(contents.length / each);
  const first = 3 + images;
  const stream = (dict, data) => `<<${dict}/Length ${data.length}>>stream\n${data}\nendstream`;
  const objects = [
    '<</Type/Catalog/Pages 2 0 R>>',
    `<</Type/Pages/Count ${contents.length}/Kids[${contents.map((_, i) => `${first + 2 * i} 0 R`).join(' ')}]>>`,
    ...Array.from({ length: images }, () => stream(`/Type/XObject/Subtype/Image/Width ${width}/Height ${height}/ColorSpace/DeviceRGB/BitsPerComponent 8`, 'x'.repeat(width * height * 3))),
    ...contents.flatMap((c, i) => [`<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]/Contents ${first + 1 + 2 * i} 0 R/Resources<</XObject<</I ${3 + Math.floor(i / each)} 0 R>>>>>>`, stream('', c)]),
  ];
  return new TextEncoder().encode(`%PDF-1.7\n${objects.map((o, i) => `${i + 1} 0 obj\n${o}\nendobj\n`).join('')}trailer<</Root 1 0 R/Size ${objects.length + 1}>>\n%%EOF`);
}

describe('with the real PDF.js', () => {
  let task;
  afterEach(() => task?.destroy());
  async function open(contents, limits, image, options) {
    const [page, reader] = connection();
    limitPages(reader, { ...LIMITS, ...limits });
    WorkerMessageHandler.initializeFromPort(reader);
    task = getDocument({ data: pdf(contents, image), worker: PDFWorker.create({ port: page, verbosity: VerbosityLevel.ERRORS }), verbosity: VerbosityLevel.ERRORS, useWasm: false, ...options });
    const doc = await task.promise;
    const signs = (sign) => () => reader.sent.filter((m) => sign in m).map((m) => m[sign]);
    return { doc, lacks: signs('lacks'), sent: () => reader.sent };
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
    await expect.poll(lacks).toEqual([1]);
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
    await expect.poll(lacks).toEqual([0]);
  });

  it('tells each page of a shared image that is missing', async () => {
    const { doc, lacks } = await open(Array(4).fill('/I Do'), {}, [20, 20]);
    const { imageTurn } = globalThis;
    globalThis.imageTurn = async () => false;
    for (const n of [1, 2, 3, 4]) await (await doc.getPage(n)).getOperatorList();
    globalThis.imageTurn = imageTurn;
    await expect.poll(lacks).toEqual([0, 1, 2, 3]);
  });

  it('gives the turn to the next when an image is on its way', async () => {
    const { doc, sent } = await open(Array(3).fill('10 0 0 10 0 0 cm /I Do'), { together: 1 }, [20, 20, 1], { maxImageSize: 500 });
    await Promise.all([1, 2, 3].map(async (n) => (await doc.getPage(n)).getOperatorList()));
    const images = () => sent().filter((m) => m.action === 'obj');
    await expect.poll(() => images().length).toBe(3);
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
    expect(LIMITS).toMatchObject({ orders: 1_000_000, pathBytes: 32 * 2 ** 20, pixels: 64 * 2 ** 20 });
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
  });
});
