// SPDX-License-Identifier: MPL-2.0

// What drawing may cost, in the worker that draws. A browser may only write
// down what is to be drawn, and do it later in another process. A small file
// can order minutes of work that way in a moment, and whoever then needs the
// picture waits for all of it: in WebKit that was the page itself, for 15
// seconds, when no graphics processor drew. So the worker never gets far ahead
// of the drawing: after some orders it reads a pixel, which waits until they
// are done.
//
// A dashed line costs as much as it has dashes. Dashes finer than a pixel are
// drawn as the solid line that they look like. All others are drawn as they
// are, or left out when there are too many, and the page says so.
const ORDERS = ['stroke', 'fill', 'fillRect', 'strokeRect', 'fillText', 'strokeText', 'drawImage', 'putImageData', 'clip'];
/** Milliseconds: a wait is to be shorter than `LONG`, and is worth it from `SHORT` on. */
const [SHORT, LONG] = [5, 40];
/** An order for every so many corners of a path, and dashes. */
const PER_ORDER = 256;
/** Pixels of the canvas: a dash and its gap together, below which nobody sees them. */
const FINEST = 1;
/** How often the edges of one order may cross the page. WebKit stops for seconds when they are more: it draws an order in one go. */
const MOST_CROSSINGS = { fill: 2000, clip: 2000, stroke: 40_000 };
/**
 * Dashes in one line, which nothing can interrupt: WebKit needs up to half a
 * second for so many, and may do two before it shows a frame. And on the whole
 * page. A grid of a millimeter has 125,000 dots.
 */
const [MOST_IN_LINE, MOST_DASHES] = [500_000, 10_000_000];
/** A dash on a curve takes WebKit as long as so many on a straight line. For each `WIDE` pixels of its width, it is one more. */
const [CURVED, WIDE] = [8, 100];
/** Longer than any page, and still a number when a browser that keeps 32 bits adds some of them. */
const LONGEST_DASH = 1e30;
/** How many times larger than its font a letter may be drawn: beyond that, WebKit stops for seconds. PDF.js makes fonts 100 pixels high at most. */
const LARGEST_LETTER = 10_000;
/** The edge of a letter is about so many times as long as the letter is high. */
const AROUND = 5;
/** An order for every so many pieces that a pattern covers the page with. */
const TILES_PER_ORDER = 16_384;

let most = 32;
let orders = 0;

/** Wait until everything is drawn. */
function catchUp(context) {
  orders = 0;
  if (!context?.canvas.width || !context.canvas.height) return;
  const began = performance.now();
  context.getImageData(0, 0, 1, 1);
  const took = performance.now() - began;
  if (took > LONG) most = Math.max(1, most >> 1);
  else if (took < SHORT) most = Math.min(4096, most * 2);
}

// ---- the budget of the page ------------------------------------------------
/** The page tells which drawing begins; `lacks` answers with that. */
let drawing = null;
let dashes = 0;
let over = false;
let said = false;
function lacks() {
  if (!said) self.postMessage({ lacks: drawing });
  said = true;
}
self.addEventListener('message', ({ data }) => {
  if (data?.drawing === undefined) return;
  drawing = data.drawing;
  dashes = 0;
  over = said = false;
});

// ---- how long a path is ----------------------------------------------------
/** `curved`: how much of the length is not straight. `start`: where closing the path leads back to.
 * @type {WeakMap<Path2D, { corners: number, length: number, curved: number, x: number, y: number, start: number[] }>} */
const sizes = new WeakMap();
const sizeOf = (path) => {
  let size = sizes.get(path);
  if (!size) sizes.set(path, (size = { corners: 0, length: 0, curved: 0, x: 0, y: 0, start: [0, 0] }));
  return size;
};
/** The canvas ignores a point that has no place. */
const placed = (points) => points.every(Number.isFinite);
/** For each way to draw a line: where in its arguments the points are. All of them make it longer. */
for (const [name, points] of [['moveTo', 1], ['lineTo', 1], ['quadraticCurveTo', 2], ['bezierCurveTo', 3]]) {
  const order = Path2D.prototype[name];
  Path2D.prototype[name] = function (...args) {
    if (!placed(args)) return;
    const size = sizeOf(this);
    size.corners++;
    const { x, y } = size;
    let length = 0;
    for (let i = 0; i < 2 * points; i += 2) {
      if (name !== 'moveTo') length += Math.hypot(args[i] - size.x, args[i + 1] - size.y);
      [size.x, size.y] = [args[i], args[i + 1]];
    }
    if (points > 1) {
      // A curve is longer than the way straight to its end, and shorter than the one along its points.
      length = (length + Math.hypot(size.x - x, size.y - y)) / 2;
      size.curved += length;
    }
    size.length += length;
    if (name === 'moveTo') size.start = [size.x, size.y];
    return order.apply(this, args);
  };
}
const { closePath, rect, addPath } = Path2D.prototype;
Path2D.prototype.closePath = function () {
  const size = sizeOf(this);
  size.corners++;
  size.length += Math.hypot(size.start[0] - size.x, size.start[1] - size.y);
  [size.x, size.y] = size.start;
  return closePath.call(this);
};
Path2D.prototype.rect = function (x, y, width, height) {
  if (!placed([x, y, width, height])) return;
  const size = sizeOf(this);
  size.corners += 4;
  size.length += 2 * (Math.abs(width) + Math.abs(height));
  size.start = [size.x, size.y] = [x, y];
  return rect.call(this, x, y, width, height);
};
Path2D.prototype.addPath = function (other, matrix) {
  const scale = matrix ? scaleOf(matrix) : 1;
  if (!placed([scale])) return;
  const [size, more] = [sizeOf(this), sizeOf(other)];
  size.corners += more.corners;
  size.length += more.length * scale;
  size.curved += more.curved * scale;
  return addPath.call(this, other, matrix);
};
/** How many times longer a line can get. */
function scaleOf({ a = 1, b = 0, c = 0, d = 1 }) {
  return (Math.hypot(a + d, b - c) + Math.hypot(a - d, b + c)) / 2;
}

/** Which part of a dashed line is painted, from 0 to 1. The caps of its dashes reach into the gaps. */
function paintedPart(pattern, period, { lineCap, lineWidth }) {
  let painted = 0;
  for (let i = 0; i < pattern.length; i += 2) {
    const gap = pattern[i + 1];
    painted += pattern[i];
    if (lineCap === 'square') painted += Math.min(gap, lineWidth);
    // Two half circles: how far they reach is another thing in the middle of the line than at its edge.
    else if (lineCap === 'round') for (let j = 0.5; j < 16; j++) painted += Math.min(gap, lineWidth * Math.sqrt(1 - (j / 16) ** 2)) / 16;
  }
  return painted / period;
}

const heightOf = (context) => parseFloat(/([\d.]+)px/.exec(context.font)[1]);
/** How long the line is that an order draws. Without a path, it is the last one of the canvas. */
function lengthOf(context, [what]) {
  if (typeof what === 'string') {
    const length = AROUND * heightOf(context) * what.length;
    return { length, curved: length };
  }
  return what ? sizeOf(what) : { length: context.canvas.width + context.canvas.height, curved: 0 };
}

/** Stroke a dashed path or letters, or what it looks like. */
function strokeDashed(context, stroke, args, pattern, period) {
  const scale = scaleOf(context.getTransform());
  if (period * scale >= FINEST) {
    const { length, curved } = lengthOf(context, args);
    const price = 1 + (context.lineWidth * scale) / WIDE;
    const more = (length * price + curved * (CURVED - 1)) / period;
    if (!(more <= MOST_IN_LINE && dashes + more <= MOST_DASHES)) return lacks();
    dashes += more;
    orders += more / PER_ORDER;
    return stroke.apply(context, args);
  }
  const { globalAlpha } = context;
  context.setLineDash([]);
  // Half of it is there, so it is half as dark.
  context.globalAlpha = globalAlpha * paintedPart(pattern, period, context);
  stroke.apply(context, args);
  context.globalAlpha = globalAlpha;
  context.setLineDash(pattern);
}

const context = OffscreenCanvasRenderingContext2D.prototype;
for (const name of ORDERS) {
  const order = context[name];
  context[name] = function (...args) {
    if (over) return;
    let cost = 1;
    const path = args[0] instanceof Path2D ? args[0] : null;
    if (path && MOST_CROSSINGS[name]) {
      const { corners, length } = sizeOf(path);
      // However long a line is, it crosses the page once, and a curve at most three times.
      const crossings = Math.min(3 * corners, (length * scaleOf(this.getTransform())) / Math.hypot(this.canvas.width, this.canvas.height));
      if (!(crossings <= MOST_CROSSINGS[name])) {
        lacks();
        // Without its frame, the rest would cover the page.
        if (name === 'clip') over = true;
        return;
      }
      cost += corners / PER_ORDER + crossings / 32;
    }
    if (name.endsWith('Text') && !(scaleOf(this.getTransform()) <= LARGEST_LETTER)) return lacks();
    const pattern = name.startsWith('stroke') ? this.getLineDash() : [];
    const period = pattern.reduce((a, b) => a + b, 0);
    if (period) {
      // WebKit counts the dashes before the beginning one by one, for seconds when there are billions.
      const phase = this.lineDashOffset % period || 0;
      this.lineDashOffset = phase < 0 ? phase + period : phase;
    }
    if (period && name !== 'strokeRect') strokeDashed(this, order, args, pattern, period);
    else order.apply(this, args);
    orders += cost;
    if (orders >= most) catchUp(this);
  };
}

const { setLineDash, createPattern } = context;
context.setLineDash = function (pattern) {
  setLineDash.call(this, pattern.map((part) => Math.min(part, LONGEST_DASH)));
};
context.createPattern = function (tile, repeat) {
  // PDF.js makes one for each order that it is for.
  if (repeat === 'repeat') orders += (this.canvas.width * this.canvas.height) / Math.max(1, tile.width * tile.height) / TILES_PER_ORDER;
  return createPattern.call(this, tile, repeat);
};

const { transferToImageBitmap } = OffscreenCanvas.prototype;
OffscreenCanvas.prototype.transferToImageBitmap = function () {
  catchUp(this.getContext('2d'));
  return transferToImageBitmap.call(this);
};
const { createImageBitmap } = self;
self.createImageBitmap = (source, ...more) => {
  if (source instanceof OffscreenCanvas) catchUp(source.getContext('2d'));
  return createImageBitmap.call(self, source, ...more);
};
