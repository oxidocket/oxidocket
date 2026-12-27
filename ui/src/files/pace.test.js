// SPDX-License-Identifier: MPL-2.0

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

let page;
let time;
let cost;
/** Orders that are written down and not drawn yet, and the most there have been. */
let waiting;
let most;
let strokes;
/** Canvases that no page has: they stay when one ends. */
let Plain;
beforeEach(async () => {
  [time, cost, waiting, most] = [0, 0, 0, 0];
  strokes = [];
  class Context {
    constructor(canvas) { this.canvas = canvas; }
    stroke() { strokes.push([this.dash, this.globalAlpha, this.lineDashOffset]); most = Math.max(most, ++waiting); }
    dash = [];
    lineDashOffset = 0;
    globalAlpha = 1;
    lineWidth = 0;
    font = '100px sans-serif';
    setLineDash(dash) { this.dash = dash; }
    getLineDash() { return this.dash; }
    getTransform() { return { a: 2, b: 0, c: 0, d: 2 }; }
    createPattern() { return {}; }
    getImageData() { time += waiting * cost; waiting = 0; }
  }
  for (const name of ['fill', 'fillRect', 'strokeRect', 'fillText', 'strokeText', 'drawImage', 'putImageData', 'clip']) Context.prototype[name] = Context.prototype.stroke;
  class Canvas {
    #size;
    constructor(width = 9, height = 9) { this.#size = [width, height]; }
    get width() { return this.#size[0]; }
    set width(width) { this.#size[0] = width; }
    get height() { return this.#size[1]; }
    set height(height) { this.#size[1] = height; }
    context = new Context(this);
    getContext() { return this.context; }
    transferToImageBitmap() { return { waiting }; }
  }
  Plain = Canvas;
  vi.stubGlobal('OffscreenCanvasRenderingContext2D', Context);
  page = Object.assign(new EventTarget(), { OffscreenCanvas: Canvas, MessageChannel: class { port1 = {}; port2 = { postMessage: (data) => this.port1.onmessage?.({ data }) }; }, createImageBitmap: async () => ({ waiting }), postMessage: vi.fn() });
  vi.stubGlobal('self', page);
  vi.stubGlobal('Path2D', class { moveTo() {} lineTo() {} quadraticCurveTo() {} bezierCurveTo() {} closePath() {} rect() {} addPath() {} });
  vi.stubGlobal('performance', { now: () => (time += 0.01) });
  vi.stubGlobal('OffscreenCanvas', Canvas);
  vi.resetModules();
  await import('./pace.js');
  // In a worker, they are the same.
  vi.stubGlobal('OffscreenCanvas', page.OffscreenCanvas);
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it('does not get far ahead of slow drawing', () => {
  const { context } = new Plain();
  cost = 20;
  for (let i = 0; i < 1000; i++) context.stroke();
  // It finds out with the first ones, and then waits after every few.
  expect(most).toBe(32);
  most = 0;
  for (let i = 0; i < 1000; i++) context.drawImage({ width: 9, height: 9 });
  expect(most * cost).toBeLessThanOrEqual(40);
});

it('rarely waits when drawing is quick', () => {
  const { context } = new Plain();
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

/** Not along the side of the page: such edges cost less, see the last test. */
const line = (length, corners = 1) => {
  const path = new Path2D();
  path.moveTo(0, 0);
  const [x, y] = [0.8, 0.6].map((part) => (part * length) / corners);
  for (let i = 1; i <= corners; i++) path.lineTo(x * i, y * i);
  return path;
};
const begin = (drawing) => page.dispatchEvent(new MessageEvent('message', { data: { drawing } }));

it('draws dashes that nobody can see as the line they look like', () => {
  const canvas = new Plain();
  canvas.width = canvas.height = 1000;
  const { context } = canvas;
  context.setLineDash([0.1, 0.3]);
  context.globalAlpha = 0.8;
  context.stroke(line(100));
  expect(strokes).toEqual([[[], 0.2, 0]]);
  expect([context.dash, context.globalAlpha]).toEqual([[0.1, 0.3], 0.8]);
  // The ends of the dashes fill the gaps, and no more than that.
  Object.assign(context, { lineWidth: 10, lineCap: 'square' });
  context.stroke(line(100));
  context.lineCap = 'round';
  context.stroke(line(100));
  for (const [, alpha] of strokes.splice(1)) expect(alpha).toBeCloseTo(0.8, 1);
  Object.assign(context, { lineWidth: 0, lineCap: 'butt' });
  // Others stay as they are, however many.
  context.setLineDash([0.25, 0.25]);
  context.stroke(line(1.6e5));
  expect(strokes.slice(1)).toEqual([[[0.25, 0.25], 0.8, 0]]);
});

/** A canvas on which the lines of these tests cross the page a few times only. */
const large = () => {
  const canvas = new Plain();
  canvas.width = canvas.height = 1000;
  return canvas.context;
};

it('leaves out dashed lines when the page has too many, and begins anew with the next', () => {
  const context = large();
  begin(7);
  context.setLineDash([1, 1]);
  const path = line(5.5e5);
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
  expect([drawn(line(6.6e5)), drawn(line(6.7e5))]).toEqual([true, false]);
  // All parts of a curve count, and eight times.
  expect(drawn(curve('bezierCurveTo', 2.7e4, 0, 5.4e4, 0, 8.2e4, 0))).toBe(true);
  expect(drawn(curve('bezierCurveTo', 2.8e4, 0, 5.6e4, 0, 8.5e4, 0))).toBe(false);
  expect(drawn(curve('quadraticCurveTo', 4e4, 0, 8.5e4, 0))).toBe(false);
  // A quarter of a circle, 1.57 of its radius long, and not 1.77 as its points are apart.
  const quarter = (r) => curve('bezierCurveTo', 0.5523 * r, 0, r, 0.4477 * r, r, r);
  expect([drawn(quarter(5.1e4)), drawn(quarter(5.5e4))]).toEqual([true, false]);
  // Also when it is a part of another, made larger.
  expect([drawn(joined(line(6.6e5))), drawn(joined(line(6.7e5)))]).toEqual([true, false]);
  expect(drawn(joined(line(3.5e5), { a: 0, b: 2, c: -2, d: 0 }))).toBe(false);
  expect(drawn(joined(line(3.5e5), { a: 1, b: 0, c: 0, d: 2 }))).toBe(false);
  expect(drawn(joined(curve('quadraticCurveTo', 4e4, 0, 8.5e4, 0)))).toBe(false);
  // And the wider, the fewer. Two pixels for one: this one is 300 wide, and a dash costs as much as four.
  context.lineWidth = 150;
  expect([drawn(line(1.65e5)), drawn(line(1.68e5))]).toEqual([true, false]);
  context.lineWidth = 0;
  // Without a path of its own, it is the last one of the canvas. It has no size, so it is about a page.
  context.canvas.width = 6.7e5;
  expect(drawn()).toBe(false);
});

it('waits after a line with many dashes, and one that crosses the page often', () => {
  const context = large();
  const reads = vi.spyOn(context, 'getImageData');
  context.setLineDash([1, 1]);
  // 2,500 dashes take 1.9 ms, and it waits after 4.
  context.stroke(line(5000));
  expect(reads).not.toHaveBeenCalled();
  context.stroke(line(5000));
  context.stroke(line(5000));
  expect(reads).toHaveBeenCalledTimes(1);
  context.setLineDash([]);
  // It was quick, so the next wait is after 8 ms. This crosses the page a thousand times.
  context.stroke(line(7.07e5, 1000));
  expect(reads).toHaveBeenCalledTimes(1);
  context.stroke(line(7.07e5, 1000));
  expect(reads).toHaveBeenCalledTimes(2);
});

it('knows what makes an order costly', () => {
  const context = large();
  /** Whether so much of it, and a little more, is drawn. */
  const fits = (name, make, n) =>
    [n, 1.1 * n].map((each) => {
      begin(1);
      const before = strokes.length;
      context[name](make(Math.round(each)));
      return strokes.length > before;
    });
  // Two pixels for one, and a page is 1414 across.
  const across = (n) => line(707 * n, n);
  const bent = (n) => {
    const path = new Path2D();
    for (let i = 0; i < n; i++) path.bezierCurveTo(...(i % 2 ? [200, 0, 100, 0, 0, 0] : [100, 0, 200, 0, 300, 0]));
    return path;
  };
  // Lines that cross the page, more so when they are wide or curved.
  expect(fits('stroke', across, 51_000)).toEqual([true, false]);
  expect(fits('stroke', bent, 47_000)).toEqual([true, false]);
  context.lineWidth = 150;
  expect(fits('stroke', across, 26_000)).toEqual([true, false]);
  // Areas: twice as many edges cost four times as much.
  for (const name of ['fill', 'clip']) {
    expect(fits(name, across, 2380)).toEqual([true, false]);
    expect(fits(name, bent, 3250)).toEqual([true, false]);
  }
  // On a canvas twice as large, a line that crosses it costs more.
  const { width, height } = context.canvas;
  [context.canvas.width, context.canvas.height, context.lineWidth] = [3692, 0, 0];
  const farther = (n) => line(1846 * n, n);
  expect(fits('stroke', farther, 26_000)).toEqual([true, false]);
  expect(fits('fill', farther, 1690)).toEqual([true, false]);
  [context.canvas.width, context.canvas.height] = [width, height];
  // Corners alone.
  const dust = (n) => line(1, n);
  context.lineWidth = 0;
  expect(fits('stroke', dust, 950_000)).toEqual([true, false]);
  expect(fits('fill', dust, 2_950_000)).toEqual([true, false]);
  const boxes = (n) => {
    const path = new Path2D();
    for (let i = 0; i < n; i++) path.rect(0, 0, 0, 0);
    return path;
  };
  expect(fits('stroke', boxes, 240_000)).toEqual([true, false]);
  // A pattern with many lengths has as many dashes.
  context.setLineDash(Array(100).fill(1));
  expect(fits('stroke', line, 6.4e5)).toEqual([true, false]);
  // The dashes and the line itself have one limit together.
  context.setLineDash([1, 1]);
  expect(fits('stroke', (n) => line(n, 600_000), 250_000)).toEqual([true, false]);
  context.setLineDash([...Array(99).fill(0.001), 1]);
  expect(fits('stroke', line, 7000)).toEqual([true, false]);
  context.setLineDash(Array(1000).fill(1));
  context.stroke(line(1));
  const { length } = strokes;
  context.setLineDash(Array(1002).fill(1));
  context.stroke(line(1));
  expect(strokes).toHaveLength(length);
});

it('gives up a costly page without the permit, before it draws what is costly', () => {
  const context = large();
  const ask = (drawing, permit) => page.dispatchEvent(new MessageEvent('message', { data: { drawing, permit } }));
  const path = line(1.6e5);
  context.setLineDash([1, 1]);
  ask(1, false);
  // 80,000 dashes: 60 ms, and 100 are cheap.
  context.stroke(path);
  expect(page.postMessage).not.toHaveBeenCalled();
  for (let i = 0; i < 3; i++) context.stroke(path);
  context.fillText('a', 0, 0);
  expect(strokes).toHaveLength(1);
  expect(page.postMessage.mock.calls).toEqual([[{ costly: 1 }]]);
  ask(2, true);
  for (let i = 0; i < 3; i++) context.stroke(path);
  expect(strokes).toHaveLength(4);
  expect(page.postMessage).toHaveBeenCalledTimes(1);
  // Also for images, patterns and clips that need a mask.
  for (const order of [
    () => context.drawImage({ width: 12_000, height: 12_000 }),
    () => (context.createPattern({ width: 1, height: 1 }, 'repeat'), context.createPattern({ width: 1, height: 1 }, 'repeat')),
    () => { for (let i = 0; i < 130; i++) context.clip(line(1, 7)); },
    () => { for (let i = 0; i < 2100; i++) context.clip(line(1, 4)); },
  ]) {
    page.postMessage.mockClear();
    ask(3, false);
    order();
    expect(page.postMessage.mock.calls).toEqual([[{ costly: 3 }]]);
  }
  page.postMessage.mockClear();
  ask(4, false);
  for (let i = 0; i < 1000; i++) (context.clip(line(1, 5)), context.fillText('a', 0, 0));
  expect(page.postMessage).not.toHaveBeenCalled();
});

it('never owes more than one costly order, however quick all before it was', () => {
  const context = large();
  begin(1);
  cost = 0;
  for (let i = 0; i < 20_000; i++) context.fillText('a', 0, 0);
  const reads = vi.spyOn(context, 'getImageData');
  context.setLineDash([1, 1]);
  // 100,000 dashes: 75 ms each.
  for (let i = 0; i < 12; i++) context.stroke(line(2e5));
  expect(reads.mock.calls.length).toBeGreaterThanOrEqual(3);
  // Also when each is small: 1.9 ms.
  reads.mockClear();
  for (let i = 0; i < 540; i++) context.stroke(line(5000));
  expect(reads.mock.calls.length).toBeGreaterThanOrEqual(3);
  // And no more often than that.
  expect(reads.mock.calls.length).toBeLessThan(12);
});

it('rests after what took long, so that the tab gets its turn', () => {
  const context = large();
  /** How long it takes until the next order can come. */
  const wait = (each) => {
    cost = each;
    context.fillText('a', 0, 0);
    const before = time;
    new Plain().transferToImageBitmap.call(context.canvas);
    return time - before;
  };
  expect(wait(200)).toBeCloseTo(225, 0);
  expect(wait(20)).toBeCloseTo(20, 0);
});

it('does not wait more often because another page is slow', () => {
  const context = large();
  cost = 100;
  page.dispatchEvent(new MessageEvent('message', { data: { drawing: 1, permit: false } }));
  const reads = vi.spyOn(context, 'getImageData');
  for (let i = 0; i < 4000; i++) context.fillText('a', 0, 0);
  expect(reads.mock.calls.length).toBeLessThan(8);
});

it('leaves out what crosses the page too often, and all that such a frame should hold', () => {
  const context = large();
  const often = line(3e6, 5000);
  begin(1);
  context.fill(often);
  expect(page.postMessage.mock.calls).toEqual([[{ lacks: 1 }]]);
  expect(strokes).toHaveLength(0);
  // A single shape does not cross it often, however large it is.
  begin(4);
  const box = new Path2D();
  box.rect(-1e38, -1e38, 2e38, 2e38);
  for (const name of ['clip', 'fill', 'stroke']) context[name](box);
  expect(strokes).toHaveLength(3);
  begin(2);
  context.clip(often);
  context.fill(line(1));
  expect(strokes).toHaveLength(3);
  expect(page.postMessage).toHaveBeenLastCalledWith({ lacks: 2 });
  // The next page begins anew.
  begin(3);
  context.fill(line(1));
  expect(strokes).toHaveLength(4);
});

it('counts a path with many corners as many orders, also when it is part of another', () => {
  const { context } = new Plain();
  const reads = vi.spyOn(context, 'getImageData');
  const outer = new Path2D();
  outer.addPath(line(100, 60_000));
  context.fill(line(100, 100));
  expect(reads).not.toHaveBeenCalled();
  context.fill(outer);
  expect(reads).toHaveBeenCalledTimes(1);
});

it('begins a dashed line at most one period in: a browser may count all dashes before that', () => {
  const context = large();
  const begun = (dash, phase, order = 'stroke') => {
    Object.assign(context, { lineDashOffset: phase });
    context.setLineDash(dash);
    context[order](line(100));
    return strokes.at(-1)[2];
  };
  expect(begun([1, 1], 1e12 + 1.5)).toBe(1.5);
  expect(begun([1, 1], -1e12 - 0.5)).toBe(1.5);
  expect(begun([1, 1], 1.5)).toBe(1.5);
  expect(begun([1, 1], 2)).toBe(0);
  expect(begun([2, 2], 1e38, 'strokeText')).toBeLessThan(4);
  // A canvas may hold a number in fewer bits, in which this one is too large.
  expect(begun([1, 1], Infinity)).toBe(0);
  expect(begun([1, 1], -Infinity)).toBe(0);
});

it('counts the line that closes a path, and goes on from where the path began', () => {
  const context = large();
  context.setLineDash([1, 1]);
  const loops = (n) => {
    const path = new Path2D();
    path.moveTo(0, 0);
    for (let i = 0; i < n; i++) (path.lineTo(1e4, 0), path.closePath());
    return path;
  };
  context.stroke(loops(33));
  expect(strokes).toHaveLength(1);
  context.stroke(loops(34));
  expect(strokes).toHaveLength(1);
  // A rectangle is four lines, and what comes after it begins at its corner.
  const box = new Path2D();
  box.rect(0, 0, 1.6e5, 1.6e5);
  context.stroke(box);
  expect(strokes).toHaveLength(2);
  box.lineTo(5e4, 0);
  context.stroke(box);
  expect(strokes).toHaveLength(2);
  // Also when it began far away.
  for (const begin of [(path) => path.moveTo(1e7, 0), (path) => path.rect(1e7, 0, 1, 1)]) {
    const far = new Path2D();
    begin(far);
    far.lineTo(1e7, 9);
    far.closePath();
    context.stroke(far);
  }
  expect(strokes).toHaveLength(4);
});

it('does not let numbers through that cannot be compared', () => {
  const context = large();
  // The canvas ignores a point that is nowhere, so it counts for nothing.
  const path = line(100);
  path.lineTo(Infinity, 0);
  path.bezierCurveTo(NaN, 0, 0, 0, 0, 0);
  path.rect(0, 0, -Infinity, 1);
  path.addPath(line(1e9, 9000), { a: NaN });
  context.fill(path);
  context.setLineDash([1, 1]);
  context.stroke(path);
  context.setLineDash([]);
  expect(strokes).toHaveLength(2);
  strokes.pop();
  expect(page.postMessage).not.toHaveBeenCalled();
  // A page made larger again and again.
  context.getTransform = () => ({ a: 1e200, b: 0, c: 0, d: 1e200 });
  context.fill(line(100, 9000));
  expect(strokes).toHaveLength(1);
  context.setLineDash([1, 1]);
  context.stroke(line(1e30));
  expect(strokes).toHaveLength(1);
  context.lineWidth = Infinity;
  context.stroke(line(0));
  expect(strokes).toHaveLength(1);
  expect(page.postMessage).toHaveBeenCalledTimes(1);
  begin(1);
  context.setLineDash([]);
  context.getTransform = () => ({ a: Infinity, b: NaN, c: NaN, d: Infinity });
  context.fill(line(100, 9000));
  expect(strokes).toHaveLength(1);
});

it('gives the canvas no dash that is too long for it', () => {
  const context = large();
  context.setLineDash([3, 1e300]);
  expect(context.getLineDash()).toEqual([3, 1e30]);
  context.setLineDash([3, Infinity]);
  expect(context.getLineDash()).toEqual([3, 1e30]);
  context.setLineDash([0.1, 0.2]);
  expect(context.getLineDash()).toEqual([0.1, 0.2]);
});

it('leaves out letters that are thousands of pages large', () => {
  const context = large();
  const orders = ['fillText', 'strokeText'];
  context.getTransform = () => ({ a: 0, b: 9e3, c: -9e3, d: 0 });
  for (const name of orders) context[name]('a', 0, 0);
  expect(strokes).toHaveLength(2);
  expect(page.postMessage).not.toHaveBeenCalled();
  context.getTransform = () => ({ a: 0, b: 1.1e4, c: -1.1e4, d: 0 });
  for (const name of orders) context[name]('a', 0, 0);
  context.getTransform = () => ({ a: NaN, b: 0, c: 0, d: 1 });
  for (const name of orders) context[name]('a', 0, 0);
  expect(strokes).toHaveLength(2);
  expect(page.postMessage).toHaveBeenCalledTimes(1);
});

it('counts the dashes around letters, too', () => {
  const context = large();
  context.getTransform = () => ({ a: 1000, b: 0, c: 0, d: 1000 });
  // The edge of a letter is about five times as long as the letter is high, and curved.
  context.setLineDash([0.0075, 0.0075]);
  context.strokeText('a', 0, 0);
  expect(strokes).toHaveLength(1);
  context.strokeText('ab', 0, 0);
  expect(strokes).toHaveLength(1);
  expect(page.postMessage).toHaveBeenCalledTimes(1);
});

it('waits sooner when a page is tiled with small pieces', () => {
  const context = large();
  const reads = vi.spyOn(context, 'getImageData');
  const tiled = (side) => {
    context.createPattern({ width: side, height: side }, 'repeat');
    context.fillRect(0, 0, 1, 1);
  };
  for (let i = 0; i < 20; i++) tiled(100);
  expect(reads).not.toHaveBeenCalled();
  tiled(1);
  expect(reads).toHaveBeenCalledTimes(1);
});

describe('while others have their turn', () => {
  const tell = (data) => page.dispatchEvent(new MessageEvent('message', { data }));
  /** As PDF.js does between two portions. */
  function between() {
    const channel = new page.MessageChannel();
    const goOn = vi.fn();
    channel.port1.onmessage = goOn;
    return { goOn, next: () => channel.port2.postMessage(null) };
  }

  it('stops between two portions, when all is drawn, and goes on where it was', () => {
    const context = large();
    const { goOn, next } = between();
    tell({ drawing: 1, permit: true });
    next();
    expect(goOn).toHaveBeenCalledOnce();
    context.stroke(line(1));
    expect(waiting).toBe(1);
    let left;
    page.postMessage.mockImplementation(() => (left = waiting));
    tell({ hold: 1 });
    expect(left).toBe(0);
    expect(page.postMessage.mock.calls).toEqual([[{ held: 1 }]]);
    next();
    expect(goOn).toHaveBeenCalledOnce();
    tell({ go: 1 });
    expect(goOn).toHaveBeenCalledTimes(2);
    next();
    expect(goOn).toHaveBeenCalledTimes(3);
  });

  it('may be costly from then on, and keeps what it has spent', () => {
    const context = large();
    context.setLineDash([1, 1]);
    tell({ drawing: 1, permit: false });
    context.stroke(line(1.6e5));
    tell({ hold: 1 });
    tell({ go: 1 });
    page.postMessage.mockClear();
    // 5 seconds of dashes for the page as a whole.
    for (let i = 0; i < 82; i++) context.stroke(line(1.6e5));
    expect(strokes).toHaveLength(83);
    expect(page.postMessage).not.toHaveBeenCalled();
    context.stroke(line(1.6e5));
    expect(page.postMessage.mock.calls).toEqual([[{ lacks: 1 }]]);
  });

  it('does not keep the next page when this one was given up', () => {
    const { goOn, next } = between();
    tell({ drawing: 1, permit: true });
    tell({ hold: 1 });
    next();
    tell({ drawing: 2, permit: true });
    expect(goOn).toHaveBeenCalledOnce();
    next();
    expect(goOn).toHaveBeenCalledTimes(2);
  });

  it('leaves out the rest of a single order of the document that takes seconds', () => {
    const context = large();
    const { next } = between();
    tell({ drawing: 1, permit: true });
    cost = 90;
    // A pattern whose tile holds thousands of orders: PDF.js draws it at once.
    for (let i = 0; i < 2000; i++) context.fillText('a', 0, 0);
    expect(time).toBeGreaterThan(3000);
    expect(time).toBeLessThan(6500);
    expect(page.postMessage.mock.calls).toEqual([[{ lacks: 1 }]]);
    const { length } = strokes;
    next();
    context.fillText('a', 0, 0);
    expect(strokes).toHaveLength(length + 1);
    // Many portions may take as long as they need.
    for (let i = 0; i < 60; i++) (next(), context.fillText('a', 0, 0), context.fillText('a', 0, 0));
    expect(strokes).toHaveLength(length + 121);
  });
});

it('fills a grid of thin strips, which costs little as long as no edge is slanted', () => {
  const context = large();
  let turned = { a: 1, b: 0, c: 0, d: 1 };
  context.getTransform = () => turned;
  /** `n` strips across the page, each with two edges as long as 0.7 of its diagonal. */
  const strips = (n, { slant = 0, how = 'lines' } = {}) => {
    const path = new Path2D();
    for (let i = 0; i < n; i++) {
      const y = i / n;
      if (how === 'boxes') path.rect(0, y, 1000, 0.1);
      else if (how === 'upright') {
        path.moveTo(y, 0);
        path.lineTo(y, 1000);
        path.lineTo(y + 0.1, 1000);
        path.lineTo(y + 0.1, 0);
        path.closePath();
      } else {
        path.moveTo(0, y);
        path.lineTo(1000, y + slant);
        path.lineTo(1000, y + slant + 0.1);
        path.lineTo(0, y + 0.1);
        path.closePath();
      }
    }
    return path;
  };
  const draws = (name, path) => {
    begin(1);
    const { length } = strokes;
    context[name](path);
    return strokes.length > length;
  };
  expect(draws('fill', strips(5000))).toBe(true);
  expect(draws('fill', strips(5000, { how: 'boxes' }))).toBe(true);
  expect(draws('fill', strips(5000, { how: 'upright' }))).toBe(true);
  expect(draws('fill', strips(9500))).toBe(false);
  expect(draws('fill', strips(5000, { slant: 0.01 }))).toBe(false);
  // For a clip, WebKit needs seconds when the strips are wide and overlap.
  expect(draws('clip', strips(5000))).toBe(false);
  // They are slanted when the page is, and not when it stands on its side.
  turned = { a: 0, b: 1, c: -1, d: 0 };
  expect(draws('fill', strips(5000))).toBe(true);
  turned = { a: 1, b: 0.01, c: 0, d: 1 };
  expect(draws('fill', strips(5000))).toBe(false);
  turned = { a: 1, b: 0, c: 0, d: 1 };
  const within = (matrix) => {
    const path = new Path2D();
    path.addPath(strips(5000), matrix);
    return path;
  };
  expect(draws('fill', within())).toBe(true);
  expect(draws('fill', within({ a: 1, b: 0, c: 0, d: 1 }))).toBe(true);
  expect(draws('fill', within({ a: 1, b: 0.01, c: 0, d: 1 }))).toBe(false);
  // One that crosses slanted edges costs as much as they do.
  const mixed = strips(2500);
  mixed.addPath(strips(800, { slant: 5 }));
  expect(draws('fill', strips(1600, { slant: 5 }))).toBe(true);
  expect(draws('fill', mixed)).toBe(false);
});

describe('the canvases of a page', () => {
  const ask = (data) => page.dispatchEvent(new MessageEvent('message', { data }));
  const said = () => page.postMessage.mock.calls.splice(0).map(([message]) => message);
  /** Each canvas counts as so many pixels at least. */
  const LEAST = 8192;
  const canvas = (width) => new OffscreenCanvas(width, LEAST);

  it('have room for so many pixels together, and one that has no room is not made', () => {
    ask({ drawing: 1, room: 1000 * LEAST });
    const first = canvas(600);
    canvas(400).context.fill();
    expect(said()).toEqual([]);
    // PDF.js gives one back like this.
    first.width = first.height = 0;
    const second = canvas(590);
    expect(said()).toEqual([]);
    const third = canvas(20);
    expect(third.width * third.height).toBe(1);
    third.width = third.height = 50;
    // A page can go on to ask for thousands. They are all the same one.
    expect(canvas(20)).toBe(third);
    expect(third.width * third.height).toBe(1);
    expect([second.width, second.height]).toEqual([590, LEAST]);
    // It is drawn again, with more room, so there is no need to go on.
    expect(said()).toEqual([{ large: 1 }]);
    canvas(20);
    expect(said()).toEqual([]);
    const { length } = strokes;
    second.context.fill();
    expect(strokes).toHaveLength(length);
  });

  it('end the page with the note when there is no room left for a large one', () => {
    ask({ drawing: 2, room: 1000 * LEAST, large: true });
    canvas(1000);
    for (let i = 0; i < 5; i++) canvas(1000);
    expect(said()).toEqual([{ lacks: 2 }]);
  });

  it('count when one gets another size, and do not let it', () => {
    ask({ drawing: 3, room: 1000 * LEAST, large: true });
    const each = new OffscreenCanvas(1, 1);
    [each.width, each.height] = [500, LEAST];
    const other = canvas(500);
    // One gives its old pixels back for the new ones.
    [each.width, other.height] = [500, LEAST];
    expect(said()).toEqual([]);
    each.height = LEAST + 100;
    expect(each.height).toBe(1);
    expect(said()).toEqual([{ lacks: 3 }]);
    ask({ drawing: 4, room: 1000 * LEAST, large: true });
    const wide = canvas(1000);
    wide.width = 1001;
    expect(wide.width).toBe(1);
    expect(said()).toEqual([{ lacks: 4 }]);
  });

  it('have a least price: thousands of tiny ones inside each other do not fit', () => {
    ask({ drawing: 1, room: 1000 * LEAST });
    const all = Array.from({ length: 1000 }, (_, i) => new OffscreenCanvas(1 + (i % 9), 1));
    expect(said()).toEqual([]);
    // An empty one costs nothing.
    all[0].width = 0;
    new OffscreenCanvas(3, 3);
    expect(said()).toEqual([]);
    const rest = new OffscreenCanvas(1, 1);
    expect(said()).toEqual([{ large: 1 }]);
    ask({ ended: 1 });
    // The context of the old one keeps what was saved in it.
    expect(new OffscreenCanvas(1, 1)).not.toBe(rest);
    expect(all.every(({ width }) => width === 0)).toBe(true);
  });

  describe('drawn on each other', () => {
    /** The canvases that were waited for. */
    let read;
    beforeEach(() => {
      read = [];
      // Drawing is quick, so it waits rarely for other reasons.
      const { context } = new Plain();
      for (let i = 0; i < 9000; i++) context.fill();
      vi.spyOn(OffscreenCanvasRenderingContext2D.prototype, 'getImageData').mockImplementation(function () {
        read.push(this.canvas);
      });
    });
    /** PDF.js makes one, draws it on another, and gives it back. */
    const pass = (on, pixels) => {
      const from = canvas(pixels);
      on.context.drawImage(from, 0, 0);
      from.width = from.height = 0;
    };

    it('are waited for when the browser keeps copies of as many pixels as there is room for', () => {
      ask({ drawing: 1, room: 1000 * LEAST });
      const [page, group] = [canvas(100), canvas(100)];
      pass(page, 400);
      pass(group, 400);
      expect(read).toEqual([]);
      // It is where they are drawn that has to be waited for, everywhere.
      pass(page, 400);
      expect(read).toEqual([page, group]);
      pass(page, 800);
      expect(read).toHaveLength(2);
      pass(page, 400);
      expect(read.splice(0)).toEqual([page, group, page]);
      expect(said()).toEqual([]);
    });

    it('are waited for after so many, however small they are', () => {
      ask({ drawing: 1, room: 1000 * LEAST });
      const page = canvas(100);
      for (let i = 0; i < 3003; i++) {
        const group = new OffscreenCanvas(8, 8);
        page.context.drawImage(group, 0, 0);
        group.width = group.height = 0;
      }
      expect(read).toEqual([page, page, page]);
      expect(said()).toEqual([]);
    });

    it('count as copies of a pattern, too, and one that is empty by now is not waited for', () => {
      ask({ drawing: 1, room: 1000 * LEAST });
      const [page, group] = [canvas(100), canvas(100)];
      pass(group, 400);
      group.width = 0;
      for (let i = 0; i < 2; i++) page.context.createPattern(canvas(10), 'no-repeat');
      page.context.createPattern({ width: 700, height: LEAST }, 'no-repeat');
      expect(read).toEqual([page]);
    });

    it('begin anew with each page, and pictures of the file have no copies', () => {
      for (let i = 1; i < 9; i++) {
        ask({ drawing: i, room: 1000 * LEAST });
        const page = canvas(100);
        pass(page, 800);
        page.context.drawImage({ width: 300, height: LEAST, close() {} }, 0, 0);
      }
      expect(read).toEqual([]);
    });
  });

  it('tell the garbage collector how large the copy is that a pattern keeps', () => {
    const made = vi.fn();
    vi.stubGlobal('ArrayBuffer', class { constructor(bytes) { made(bytes); } });
    canvas(100).context.createPattern({ width: 30, height: 20 }, 'no-repeat');
    expect(made).toHaveBeenCalledWith(2400);
  });

  it('are given back when the page ends, also what PDF.js forgets', () => {
    for (const end of [{ ended: 4 }, { drawing: 5, room: 1000 * LEAST }]) {
      ask({ drawing: 4, room: 1000 * LEAST });
      const forgotten = [canvas(500), canvas(500)];
      ask(end);
      expect(forgotten.map(({ width }) => width)).toEqual([0, 0]);
      ask({ drawing: 5, room: 1000 * LEAST });
      canvas(1000);
      expect(said()).toEqual([]);
    }
  });

  it('are not made any more when the page has ended, until the next one begins', () => {
    ask({ drawing: 1, room: 1000 * LEAST });
    ask({ ended: 1 });
    // PDF.js may not know yet.
    const late = canvas(500);
    late.context.fill();
    expect([late.width * late.height, strokes.length]).toEqual([1, 0]);
    ask({ drawing: 2, room: 1000 * LEAST });
    canvas(500).context.fill();
    expect(strokes).toHaveLength(1);
    expect(said()).toEqual([]);
  });

  it('are given back when a page ends that is held', () => {
    const channel = new self.MessageChannel();
    channel.port1.onmessage = vi.fn();
    ask({ drawing: 6, room: 1000 * LEAST });
    const held = canvas(500);
    ask({ hold: 6 });
    channel.port2.postMessage(null);
    expect(held.width).toBe(500);
    ask({ ended: 6 });
    expect(held.width).toBe(0);
    // PDF.js goes on, to find out that it is over.
    expect(channel.port1.onmessage).toHaveBeenCalledOnce();
    ask({ drawing: 7, room: 1000 * LEAST });
    const next = canvas(500);
    ask({ ended: 6 });
    expect(next.width).toBe(500);
  });
});
