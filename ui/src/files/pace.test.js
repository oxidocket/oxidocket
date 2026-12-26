// SPDX-License-Identifier: MPL-2.0

import { afterEach, beforeEach, expect, it, vi } from 'vitest';

let time;
let cost;
/** Orders that are written down and not drawn yet, and the most there have been. */
let waiting;
let most;
beforeEach(async () => {
  [time, cost, waiting, most] = [0, 0, 0, 0];
  class Context {
    constructor(canvas) { this.canvas = canvas; }
    stroke() { most = Math.max(most, ++waiting); }
    getImageData() { time += waiting * cost; waiting = 0; }
  }
  for (const name of ['fill', 'fillRect', 'strokeRect', 'fillText', 'strokeText', 'drawImage', 'putImageData', 'clip']) Context.prototype[name] = Context.prototype.stroke;
  class Canvas {
    width = 9;
    height = 9;
    context = new Context(this);
    getContext() { return this.context; }
    transferToImageBitmap() { return { waiting }; }
  }
  vi.stubGlobal('OffscreenCanvasRenderingContext2D', Context);
  vi.stubGlobal('OffscreenCanvas', Canvas);
  vi.stubGlobal('self', { createImageBitmap: async () => ({ waiting }) });
  vi.spyOn(performance, 'now').mockImplementation(() => time);
  vi.resetModules();
  await import('./pace.js');
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it('does not get far ahead of slow drawing', () => {
  const { context } = new OffscreenCanvas();
  cost = 20;
  for (let i = 0; i < 1000; i++) context.stroke();
  // It finds out with the first ones, and then waits after every few.
  expect(most).toBe(32);
  most = 0;
  for (let i = 0; i < 1000; i++) context.drawImage();
  expect(most * cost).toBeLessThanOrEqual(40);
});

it('rarely waits when drawing is quick', () => {
  const { context } = new OffscreenCanvas();
  const reads = vi.spyOn(context, 'getImageData');
  for (let i = 0; i < 100_000; i++) context.fill();
  expect(reads.mock.calls.length).toBeLessThan(40);
});

it('gives no picture away that is not drawn', async () => {
  const canvas = new OffscreenCanvas();
  canvas.context.fillText();
  expect(canvas.transferToImageBitmap()).toEqual({ waiting: 0 });
  canvas.context.fillText();
  expect(await self.createImageBitmap(canvas)).toEqual({ waiting: 0 });
});
