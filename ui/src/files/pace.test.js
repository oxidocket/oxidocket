// SPDX-License-Identifier: MPL-2.0

import { afterEach, beforeEach, expect, it, vi } from 'vitest';

let page;
let time;
let cost;
/** Orders that are written down and not drawn yet, and the most there have been. */
let waiting;
let most;
let strokes;
beforeEach(async () => {
  [time, cost, waiting, most] = [0, 0, 0, 0];
  strokes = [];
  class Context {
    constructor(canvas) { this.canvas = canvas; }
    stroke() { strokes.push([this.dash, this.globalAlpha]); most = Math.max(most, ++waiting); }
    dash = [];
    globalAlpha = 1;
    setLineDash(dash) { this.dash = dash; }
    getLineDash() { return this.dash; }
    getTransform() { return { a: 2, b: 0, c: 0, d: 2 }; }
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
  page = Object.assign(new EventTarget(), { createImageBitmap: async () => ({ waiting }), postMessage: vi.fn() });
  vi.stubGlobal('self', page);
  vi.stubGlobal('Path2D', class { moveTo() {} lineTo() {} quadraticCurveTo() {} bezierCurveTo() {} addPath() {} });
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

const line = (length, corners = 1) => {
  const path = new Path2D();
  path.moveTo(0, 0);
  for (let i = 1; i <= corners; i++) path.lineTo((length * i) / corners, 0);
  return path;
};
const begin = (drawing) => page.dispatchEvent(new MessageEvent('message', { data: { drawing } }));

it('draws dashes that nobody can see as the line they look like', () => {
  const canvas = new OffscreenCanvas();
  canvas.width = canvas.height = 1000;
  const { context } = canvas;
  context.setLineDash([0.1, 0.3]);
  context.globalAlpha = 0.8;
  context.stroke(line(100));
  expect(strokes).toEqual([[[], 0.2]]);
  expect([context.dash, context.globalAlpha]).toEqual([[0.1, 0.3], 0.8]);
  // The same for more dashes than there is room for. Others stay as they are.
  context.setLineDash([1, 1]);
  context.stroke(line(1e6));
  context.stroke(line(100));
  expect(strokes.slice(1)).toEqual([[[], 0.4], [[1, 1], 0.8]]);
});

it('stops a page with too many dashes, and begins anew with the next', () => {
  const { context } = new OffscreenCanvas();
  begin(7);
  context.setLineDash([1, 1]);
  const path = line(80_000);
  for (let i = 0; i < 100; i++) context.stroke(path);
  expect(page.postMessage.mock.calls).toEqual([[{ lacks: 7 }]]);
  expect(strokes).toHaveLength(51);
  begin(8);
  context.stroke(path);
  expect(strokes).toHaveLength(52);
});

it('leaves out what crosses the page too often, and all that such a frame should hold', () => {
  const canvas = new OffscreenCanvas();
  canvas.width = canvas.height = 1000;
  const { context } = canvas;
  begin(1);
  // Two pixels for one, and a page is 1414 across.
  context.fill(line(1.5e6));
  expect(page.postMessage.mock.calls).toEqual([[{ lacks: 1 }]]);
  expect(strokes).toHaveLength(0);
  context.fill(line(1.3e6));
  context.stroke(line(1.5e6));
  context.stroke(line(3e7));
  expect(strokes).toHaveLength(2);
  begin(2);
  context.clip(line(1.5e6));
  context.fill(line(1));
  expect(strokes).toHaveLength(2);
  expect(page.postMessage).toHaveBeenLastCalledWith({ lacks: 2 });
});

it('counts a path with many corners as many orders, also when it is part of another', () => {
  const { context } = new OffscreenCanvas();
  const reads = vi.spyOn(context, 'getImageData');
  const outer = new Path2D();
  outer.addPath(line(100, 20_000));
  context.fill(line(100, 100));
  expect(reads).not.toHaveBeenCalled();
  context.fill(outer);
  expect(reads).toHaveBeenCalledTimes(1);
});
