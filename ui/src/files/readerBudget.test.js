// SPDX-License-Identifier: MPL-2.0

import { WorkerMessageHandler } from 'pdfjs-dist/legacy/build/pdf.worker.min.mjs';
import { getDocument, PDFWorker, VerbosityLevel } from 'pdfjs-dist/legacy/build/pdf.min.mjs';
import { afterEach, describe, expect, it } from 'vitest';
import { limitPages, LIMITS, roomFor, shrink } from './readerBudget.js';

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
/** A PDF of pages with these contents, and an image `/I`. */
function pdf(contents, [width, height] = [2, 2]) {
  const stream = (dict, data) => `<<${dict}/Length ${data.length}>>stream\n${data}\nendstream`;
  const objects = [
    '<</Type/Catalog/Pages 2 0 R>>',
    `<</Type/Pages/Count ${contents.length}/Kids[${contents.map((_, i) => `${4 + 2 * i} 0 R`).join(' ')}]>>`,
    stream(`/Type/XObject/Subtype/Image/Width ${width}/Height ${height}/ColorSpace/DeviceRGB/BitsPerComponent 8`, 'x'.repeat(width * height * 3)),
    ...contents.flatMap((c, i) => [`<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]/Contents ${5 + 2 * i} 0 R/Resources<</XObject<</I 3 0 R>>>>>>`, stream('', c)]),
  ];
  return new TextEncoder().encode(`%PDF-1.7\n${objects.map((o, i) => `${i + 1} 0 obj\n${o}\nendobj\n`).join('')}trailer<</Root 1 0 R/Size ${objects.length + 1}>>\n%%EOF`);
}

describe('with the real PDF.js', () => {
  let task;
  afterEach(() => task?.destroy());
  async function open(contents, limits, image) {
    const [page, reader] = connection();
    limitPages(reader, { ...LIMITS, ...limits });
    WorkerMessageHandler.initializeFromPort(reader);
    task = getDocument({ data: pdf(contents, image), worker: PDFWorker.create({ port: page, verbosity: VerbosityLevel.ERRORS }), verbosity: VerbosityLevel.ERRORS, useWasm: false });
    const doc = await task.promise;
    const signs = (sign) => () => reader.sent.filter((m) => sign in m).map((m) => m[sign]);
    return { doc, over: signs('over'), lacks: signs('lacks'), sent: () => reader.sent };
  }
  const LINE = (n) => Array.from({ length: n }, (_, i) => `${i} 0 m 9 9 l S`).join('\n');
  const settle = () => new Promise((resolve) => setTimeout(resolve, 200));

  it('counts the orders of each page for itself, also of two at a time', async () => {
    const { doc, over } = await open([LINE(1500), LINE(1500), LINE(2500)], { orders: 2000 });
    const [first, second] = await Promise.all([1, 2].map(async (n) => (await doc.getPage(n)).getOperatorList()));
    expect([first, second].map((list) => list.fnArray.length > 1400)).toEqual([true, true]);
    expect(over()).toEqual([]);
    const third = await doc.getPage(3);
    third.getOperatorList().catch(() => {});
    await settle();
    expect(over()).toEqual([2]);
  });

  it('counts the points of a path, of which one order can have any number', async () => {
    const { doc, over } = await open([`0 0 m ${'1 1 l 9 9 l '.repeat(2000)} S`], { pathBytes: 10_000 });
    (await doc.getPage(1)).getOperatorList().catch(() => {});
    await settle();
    expect(over()).toEqual([0]);
  });

  it('leaves out images with too many pixels, and goes on', async () => {
    const { doc, over, lacks, sent } = await open(['10 0 0 10 0 0 cm /I Do'], { pixels: 100 }, [20, 20]);
    await (await doc.getPage(1)).getOperatorList();
    expect([over(), lacks()]).toEqual([[], [0]]);
    const images = sent().filter((m) => m.action === 'obj');
    expect(images).toHaveLength(1);
    expect(images[0].data).toEqual([expect.any(String), expect.anything(), 'Image', null]);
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
    let used = 0;
    const sizes = Array.from({ length: 40 }, () => {
      const size = Math.min(roomFor(used), 16e6);
      used += size;
      return size;
    });
    expect(sizes[0]).toBe(16e6);
    expect(sizes.at(-1)).toBe(2 ** 18);
    expect(used).toBeLessThan(LIMITS.pixels);
  });

  it('are made smaller by averages', () => {
    const rgb = { width: 4, height: 2, kind: 2, data: Uint8ClampedArray.from([0, 0, 0, 100, 0, 0, 9, 9, 9, 9, 9, 9, 0, 0, 0, 100, 0, 0, 9, 9, 9, 9, 9, 9]) };
    expect(shrink(rgb, 100)).toBe(rgb);
    expect(shrink(rgb, 2)).toMatchObject({ width: 2, height: 1, kind: 2, dataLen: 6, data: Uint8ClampedArray.from([50, 0, 0, 9, 9, 9]) });
    const alpha = { width: 2, height: 2, kind: 3, data: Uint8ClampedArray.from([8, 8, 8, 0, 8, 8, 8, 0, 8, 8, 8, 200, 8, 8, 8, 200]) };
    expect([...shrink(alpha, 1).data]).toEqual([8, 8, 8, 100]);
    // One bit for a pixel, and whole bytes for a row.
    const scan = { width: 4, height: 2, kind: 1, data: Uint8Array.from([0b11000000, 0b11000000]) };
    expect(shrink(scan, 2)).toMatchObject({ width: 2, height: 1, kind: 2, data: Uint8ClampedArray.from([255, 255, 255, 0, 0, 0]) });
    const unknown = { width: 9, height: 9, data: new Uint8Array(9) };
    expect(shrink(unknown, 1)).toBe(unknown);
  });
});
