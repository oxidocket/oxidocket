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
/** `curved`: how much of the length is not straight.
 * @type {WeakMap<Path2D, { corners: number, length: number, curved: number, x: number, y: number }>} */
const sizes = new WeakMap();
const sizeOf = (path) => {
  let size = sizes.get(path);
  if (!size) sizes.set(path, (size = { corners: 0, length: 0, curved: 0, x: 0, y: 0 }));
  return size;
};
/** For each way to draw a line: where in its arguments the points are. All of them make it longer. */
for (const [name, points] of [['moveTo', 1], ['lineTo', 1], ['quadraticCurveTo', 2], ['bezierCurveTo', 3]]) {
  const order = Path2D.prototype[name];
  Path2D.prototype[name] = function (...args) {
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
    return order.apply(this, args);
  };
}
const { addPath } = Path2D.prototype;
Path2D.prototype.addPath = function (other, matrix) {
  const [size, more] = [sizeOf(this), sizeOf(other)];
  size.corners += more.corners;
  const scale = matrix ? scaleOf(matrix) : 1;
  size.length += more.length * scale;
  size.curved += more.curved * scale;
  return addPath.call(this, other, matrix);
};
/** How many times longer a line can get. */
function scaleOf({ a = 1, b = 0, c = 0, d = 1 }) {
  const [sum, turned] = [a * a + b * b + c * c + d * d, a * d - b * c];
  return Math.sqrt((sum + Math.sqrt(Math.max(0, sum * sum - 4 * turned * turned))) / 2);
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

/** Stroke a dashed path, or what it looks like. */
function strokeDashed(context, stroke, args, pattern) {
  const period = pattern.reduce((a, b) => a + b, 0);
  const scale = scaleOf(context.getTransform());
  if (period * scale >= FINEST) {
    const { length, curved } = args[0] ? sizeOf(args[0]) : { length: context.canvas.width + context.canvas.height, curved: 0 };
    const price = 1 + (context.lineWidth * scale) / WIDE;
    const more = (length * price + curved * (CURVED - 1)) / period;
    if (more > MOST_IN_LINE || dashes + more > MOST_DASHES) return lacks();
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
      const crossings = (length * scaleOf(this.getTransform())) / Math.hypot(this.canvas.width, this.canvas.height);
      if (crossings > MOST_CROSSINGS[name]) {
        lacks();
        // Without its frame, the rest would cover the page.
        if (name === 'clip') over = true;
        return;
      }
      cost += corners / PER_ORDER + crossings / 32;
    }
    const pattern = name === 'stroke' ? this.getLineDash() : [];
    if (pattern.some((part) => part > 0)) strokeDashed(this, order, args, pattern);
    else order.apply(this, args);
    orders += cost;
    if (orders >= most) catchUp(this);
  };
}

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
