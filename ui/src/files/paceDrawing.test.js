// SPDX-License-Identifier: MPL-2.0

// What pace.js does to a picture, with a real canvas: the one that PDF.js
// brings along for Node. It draws with the same library as Chromium.
import { Canvas, createCanvas, Path2D as RealPath } from '@napi-rs/canvas';
import { connection, openReal, pdf } from './pdfForTests.js';
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

const Context = Object.getPrototypeOf(createCanvas(1, 1).getContext('2d')).constructor;
/** The canvas as it is, to compare with. */
const { stroke: plain, strokeText: plainText } = Context.prototype;
let page;
vi.setConfig({ testTimeout: 60_000 });
beforeAll(async () => {
  // On a busy computer, it would leave out what takes too long.
  vi.spyOn(performance, 'now').mockReturnValue(0);
  page = Object.assign(new EventTarget(), { OffscreenCanvas: Canvas, MessageChannel, createImageBitmap: async () => ({}), postMessage: vi.fn() });
  vi.stubGlobal('self', page);
  vi.stubGlobal('Path2D', RealPath);
  vi.stubGlobal('OffscreenCanvasRenderingContext2D', Context);
  vi.stubGlobal('OffscreenCanvas', Canvas);
  await import('./pace.js');
});
afterAll(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});
let number = 0;
beforeEach(() => {
  page.postMessage.mockClear();
  page.dispatchEvent(new MessageEvent('message', { data: { drawing: ++number } }));
});

const SIDE = 96;
/** How dark each pixel is, from 0 to 1, when a picture that is `finer` is made smaller again. */
function darkness(context, finer) {
  const { data } = context.getImageData(0, 0, SIDE * finer, SIDE * finer);
  const pixels = new Float64Array(SIDE * SIDE);
  for (let i = 3, at = 0; i < data.length; i += 4, at++) pixels[Math.floor(at / (SIDE * finer * finer)) * SIDE + Math.floor((at % (SIDE * finer)) / finer)] += data[i] / 255 / finer ** 2;
  return pixels;
}
/** Three lines, one of them slanted and one curved. Drawn `finer`, and made smaller again. */
function draw(stroke, { dash, cap = 'butt', width = 1, phase = 0, scale = 1 }, finer = 1) {
  const context = createCanvas(SIDE * finer, SIDE * finer).getContext('2d');
  context.scale(scale * finer, scale * finer);
  Object.assign(context, { lineCap: cap, lineWidth: width, lineDashOffset: phase });
  context.setLineDash(dash);
  const side = SIDE / scale;
  const path = new Path2D();
  path.moveTo(0, side * 0.2);
  path.lineTo(side, side * 0.2);
  path.moveTo(0, side * 0.4);
  path.lineTo(side, side * 0.6);
  path.moveTo(0, side * 0.9);
  path.bezierCurveTo(side * 0.3, side * 0.6, side * 0.6, side, side, side * 0.8);
  stroke.call(context, path);
  return darkness(context, finer);
}
const ink = (pixels) => pixels.reduce((a, b) => a + b, 0);
/** The most that a square of 8 by 8 pixels differs: what an eye sees from where it reads. */
function apart(a, b) {
  let most = 0;
  for (let y = 0; y < SIDE; y += 8) {
    for (let x = 0; x < SIDE; x += 8) {
      let sum = 0;
      for (let i = 0; i < 64; i++) sum += a[(y + (i >> 3)) * SIDE + x + (i & 7)] - b[(y + (i >> 3)) * SIDE + x + (i & 7)];
      most = Math.max(most, Math.abs(sum) / 64);
    }
  }
  return most;
}
const PATTERNS = [[3, 3], [0.6, 2.235], [0, 3], [0, 4], [1], [4, 2, 1], [6, 2, 0, 2], [0.2, 0.2], [0, 0.5]];
const CAPS = ['butt', 'round', 'square'];
/** A square on a slanted line has no direction when it comes from a dash without a length, and is wider there. */
const limit = ({ dash, cap }) => (cap === 'square' && dash.some((part, i) => !part && i % 2 === 0) ? 0.12 : 0.04);
const all = (scales) => PATTERNS.flatMap((dash) => CAPS.flatMap((cap) => [0.4, 1, 2, 8].flatMap((width) => scales.map((scale) => ({ dash, cap, width, phase: dash[0] / 2, scale })))));
const period = ({ dash, scale }) => dash.reduce((a, b) => a + b) * (dash.length % 2 ? 2 : 1) * scale;

describe('dashes on a real canvas', () => {
  it('stay as they are where they can be seen', { timeout: 60_000 }, () => {
    const seen = all([0.25, 0.5, 1, 2, 4, 8]).filter((each) => period(each) >= 1);
    expect(seen.length).toBeGreaterThan(400);
    for (const each of seen) expect(draw(Context.prototype.stroke, each), JSON.stringify(each)).toEqual(draw(plain, each));
  });

  it('stay as they are wherever they begin', () => {
    for (const dash of PATTERNS.filter((each) => each.reduce((a, b) => a + b) >= 1)) {
      const long = period({ dash, scale: 1 });
      for (const phase of [-0.5, 0.5 + long, 7 * long + 0.25, -9 * long - 0.25]) {
        const each = { dash, cap: 'butt', width: 2, phase };
        expect(apart(draw(Context.prototype.stroke, each), draw(plain, each)), JSON.stringify(each)).toBeLessThan(1e-3);
      }
    }
    // Far away, a multiple of the period.
    const [ours, theirs] = [4e6 + 1, 1].map((phase) => draw(Context.prototype.stroke, { dash: [3, 1], width: 2, phase }));
    expect(ours).toEqual(theirs);
  });

  it('look the same as a line where they are finer than a pixel, with the ends that they have', { timeout: 60_000 }, () => {
    // PDF.js makes each line at least a pixel wide. A canvas is bad at dashes that are this
    // fine, so the picture to compare with is drawn larger, where they can be seen.
    const fine = all([0.05, 0.1, 0.2, 0.3]).filter((each) => period(each) < 1).filter((each) => each.width >= 1 / each.scale || each.width === 1).map((each) => ({ ...each, width: Math.max(each.width, 1 / each.scale) }));
    expect(fine.length).toBeGreaterThan(80);
    for (const each of fine) {
      const [ours, theirs] = [draw(Context.prototype.stroke, each), draw(plain, each, 12)];
      expect(apart(ours, theirs), JSON.stringify(each)).toBeLessThan(limit(each));
    }
  });

  it('around letters are as they are, or look the same when they are finer than a pixel', () => {
    const picture = (order, dash, finer = 1) => {
      const context = createCanvas(SIDE * finer, SIDE * finer).getContext('2d');
      context.scale(finer, finer);
      Object.assign(context, { font: '90px sans-serif', lineWidth: 2 });
      context.setLineDash(dash);
      order.call(context, 'S', 15, 80);
      return darkness(context, finer);
    };
    expect(picture(Context.prototype.strokeText, [4, 3])).toEqual(picture(plainText, [4, 3]));
    expect(apart(picture(Context.prototype.strokeText, [0.4, 0.4]), picture(plainText, [0.4, 0.4], 12))).toBeLessThan(0.04);
  });

  it('are not lost when they are only dots', () => {
    const dots = { dash: [0, 3], cap: 'round', width: 2, scale: 0.3 };
    expect(ink(draw(Context.prototype.stroke, dots))).toBeGreaterThan(50);
    // Without round ends there is nothing to see, here as there.
    expect(ink(draw(Context.prototype.stroke, { ...dots, cap: 'butt' }))).toBe(0);
  });

  it('of a grid of a millimeter on a whole page are dots, and no note', () => {
    const context = createCanvas(1190, 1684).getContext('2d');
    context.scale(2, 2);
    context.lineWidth = 0.6;
    context.setLineDash([0.6, 2.235]);
    const path = new Path2D();
    for (let y = 2.835; y < 842; y += 2.835) (path.moveTo(0, y), path.lineTo(595, y));
    for (let x = 2.835; x < 595; x += 2.835) (path.moveTo(x, 0), path.lineTo(x, 842));
    const stroked = vi.spyOn(context, 'setLineDash');
    context.stroke(path);
    expect(stroked).not.toHaveBeenCalled();
    expect(page.postMessage).not.toHaveBeenCalled();
    expect(context.getImageData(0, 0, 200, 200).data.some((v) => v > 0)).toBe(true);
  });

  it('go through the drawing code of PDF.js in the same way', async () => {
    const lines = '[0 3] 0 d 1 J 2 w 0 30 m 100 30 l S [0.6 2.235] 0 d 0 J 0.6 w 0 60 m 100 60 l S';
    const task = openReal(pdf([lines]), connection());
    const first = await (await task.promise).getPage(1);
    const picture = async (scale) => {
      const canvas = createCanvas(100 * scale, 100 * scale);
      const context = canvas.getContext('2d');
      await first.render({ canvas: null, canvasContext: context, viewport: first.getViewport({ scale }) }).promise;
      // How dark each row around a line is, and the most that its pixels differ.
      return [70, 40].map((y) => {
        const { data } = context.getImageData(0, Math.floor(y * scale), 100 * scale, 1);
        const row = Array.from({ length: 100 * scale }, (_, i) => 255 - data[4 * i]).slice(5, -5);
        return [Math.max(...row), Math.max(...row) - Math.min(...row)];
      });
    };
    const [dots, dashes] = await picture(4);
    expect([dots[1], dashes[1]].every((differs) => differs > 200)).toBe(true);
    const [far, away] = await picture(0.3);
    expect(far[0]).toBeGreaterThan(60);
    expect(away[0]).toBeGreaterThan(15);
    expect(far[1]).toBeLessThan(40);
    await task.destroy();
  });
});
