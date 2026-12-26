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
    lineWidth = 0;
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
  // Others stay as they are, however many.
  context.setLineDash([0.25, 0.25]);
  context.stroke(line(2e5));
  expect(strokes.slice(1)).toEqual([[[0.25, 0.25], 0.8]]);
});

/** A canvas on which the lines of these tests cross the page a few times only. */
const large = () => {
  const canvas = new OffscreenCanvas();
  canvas.width = canvas.height = 1000;
  return canvas.context;
};

it('leaves out dashed lines when the page has too many, and begins anew with the next', () => {
  const context = large();
  begin(7);
  context.setLineDash([1, 1]);
  const path = line(8.2e5);
  for (let i = 0; i < 24; i++) context.stroke(path);
  expect(page.postMessage).not.toHaveBeenCalled();
  for (let i = 0; i < 5; i++) context.stroke(path);
  expect(page.postMessage.mock.calls).toEqual([[{ lacks: 7 }]]);
  expect(strokes).toHaveLength(24);
  // What is not dashed is there.
  context.setLineDash([]);
  context.stroke(path);
  context.setLineDash([1, 1]);
  begin(8);
  for (let i = 0; i < 24; i++) context.stroke(path);
  expect(strokes).toHaveLength(49);
  expect(page.postMessage).toHaveBeenCalledTimes(1);
});

it('leaves out a line with more dashes than can be drawn in one go: fewer on curves', () => {
  const context = large();
  context.setLineDash([1, 1]);
  const curve = (name, ...points) => {
    const path = new Path2D();
    path.moveTo(0, 0);
    path[name](...points);
    return path;
  };
  const joined = (path, matrix) => {
    const outer = new Path2D();
    outer.addPath(path, matrix);
    return outer;
  };
  const drawn = (path) => {
    const before = strokes.length;
    context.stroke(path);
    return strokes.length > before;
  };
  expect([drawn(line(9.5e5)), drawn(line(1.05e6))]).toEqual([true, false]);
  // All parts of a curve count, and eight times.
  expect(drawn(curve('bezierCurveTo', 3.5e4, 0, 7e4, 0, 1.05e5, 0))).toBe(true);
  expect(drawn(curve('bezierCurveTo', 4.5e4, 0, 9e4, 0, 1.35e5, 0))).toBe(false);
  expect(drawn(curve('quadraticCurveTo', 6e4, 0, 1.35e5, 0))).toBe(false);
  // A quarter of a circle, 1.57 of its radius long, and not 1.77 as its points are apart.
  const quarter = (r) => curve('bezierCurveTo', 0.5523 * r, 0, r, 0.4477 * r, r, r);
  expect([drawn(quarter(7.7e4)), drawn(quarter(8.3e4))]).toEqual([true, false]);
  // Also when it is a part of another, made larger.
  expect([drawn(joined(line(9.5e5))), drawn(joined(line(1.05e6)))]).toEqual([true, false]);
  expect(drawn(joined(line(5.5e5), { a: 0, b: 2, c: -2, d: 0 }))).toBe(false);
  expect(drawn(joined(curve('quadraticCurveTo', 6e4, 0, 1.35e5, 0)))).toBe(false);
  // And the wider, the fewer. Two pixels for one: this one is 300 wide, and a dash costs as much as four.
  context.lineWidth = 150;
  expect([drawn(line(2.45e5)), drawn(line(2.55e5))]).toEqual([true, false]);
  context.lineWidth = 0;
  // Without a path of its own, it is the last one of the canvas. It has no size, so it is about a page.
  context.canvas.width = 1.05e6;
  expect(drawn()).toBe(false);
});

it('waits after a line with many dashes, and one that crosses the page often', () => {
  const context = large();
  const reads = vi.spyOn(context, 'getImageData');
  context.setLineDash([1, 1]);
  context.stroke(line(2 * 256 * 20));
  expect(reads).not.toHaveBeenCalled();
  context.stroke(line(2 * 256 * 20));
  expect(reads).toHaveBeenCalledTimes(1);
  context.setLineDash([]);
  // It was quick, so the next wait is after twice as much: 64, for which it crosses 2,048 times.
  context.stroke(line(1.3e6));
  expect(reads).toHaveBeenCalledTimes(1);
  context.stroke(line(1.3e6));
  expect(reads).toHaveBeenCalledTimes(2);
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
  // The next page begins anew.
  begin(3);
  context.fill(line(1));
  expect(strokes).toHaveLength(3);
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
