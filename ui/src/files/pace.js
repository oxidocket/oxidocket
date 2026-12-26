// SPDX-License-Identifier: MPL-2.0

// What drawing may cost, in the worker that draws. A browser may only write
// down what is to be drawn, and do it later in another process. A small file
// can order minutes of work that way in a moment, and whoever then needs the
// picture waits for all of it: in WebKit that was the page itself, for 15
// seconds, when no graphics processor drew. So the worker never gets far ahead
// of the drawing: after some orders it reads a pixel, which waits until they
// are done.
//
// A dashed line costs as much as it has dashes. Dashes too fine to be seen are
// drawn as the solid line that they look like, and the others are counted.
const ORDERS = ['stroke', 'fill', 'fillRect', 'strokeRect', 'fillText', 'strokeText', 'drawImage', 'putImageData', 'clip'];
/** Milliseconds: a wait is to be shorter than `LONG`, and is worth it from `SHORT` on. */
const [SHORT, LONG] = [5, 40];
/** An order for every so many corners of a path, and dashes. */
const PER_ORDER = 256;
/** Pixels: a dash and its gap together, below which nobody sees them. */
const FINEST = 1;
/** How often the edges of one order may cross the page. WebKit stops for seconds when they are more: it draws an order in one go. */
const MOST_CROSSINGS = { fill: 2000, clip: 2000, stroke: 40_000 };
/** Dashes in one line, more than fit on a page; and on the whole page. */
const [MOST_IN_LINE, MOST_DASHES] = [50_000, 2_000_000];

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
/** @type {WeakMap<Path2D, { corners: number, length: number, x: number, y: number }>} */
const sizes = new WeakMap();
const sizeOf = (path) => {
  let size = sizes.get(path);
  if (!size) sizes.set(path, (size = { corners: 0, length: 0, x: 0, y: 0 }));
  return size;
};
/** For each way to draw a line: where in its arguments the points are. All of them make it longer. */
for (const [name, points] of [['moveTo', 1], ['lineTo', 1], ['quadraticCurveTo', 2], ['bezierCurveTo', 3]]) {
  const order = Path2D.prototype[name];
  Path2D.prototype[name] = function (...args) {
    const size = sizeOf(this);
    size.corners++;
    for (let i = 0; i < 2 * points; i += 2) {
      if (name !== 'moveTo') size.length += Math.hypot(args[i] - size.x, args[i + 1] - size.y);
      [size.x, size.y] = [args[i], args[i + 1]];
    }
    return order.apply(this, args);
  };
}
const { addPath } = Path2D.prototype;
Path2D.prototype.addPath = function (other, matrix) {
  const [size, more] = [sizeOf(this), sizeOf(other)];
  size.corners += more.corners;
  size.length += more.length * (matrix ? scaleOf(matrix) : 1);
  return addPath.call(this, other, matrix);
};
const scaleOf = ({ a = 1, b = 0, c = 0, d = 1 }) => Math.max(Math.hypot(a, b), Math.hypot(c, d));

/** Stroke a dashed path, or what it looks like. @returns {number} its dashes */
function strokeDashed(context, stroke, args, pattern) {
  const scale = scaleOf(context.getTransform());
  const period = pattern.reduce((a, b) => a + b, 0);
  const length = args[0] ? sizeOf(args[0]).length : context.canvas.width + context.canvas.height;
  const count = length / period;
  if (period * scale >= FINEST && count <= MOST_IN_LINE) {
    stroke.apply(context, args);
    return count;
  }
  const { globalAlpha } = context;
  const drawn = pattern.reduce((sum, part, i) => (i % 2 ? sum : sum + part), 0);
  context.setLineDash([]);
  // Half of it is there, so it is half as dark.
  context.globalAlpha = globalAlpha * (drawn / period);
  stroke.apply(context, args);
  context.globalAlpha = globalAlpha;
  context.setLineDash(pattern);
  return 0;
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
    if (pattern.some((part) => part > 0)) {
      const more = strokeDashed(this, order, args, pattern);
      cost += more / PER_ORDER;
      dashes += more;
      if (dashes > MOST_DASHES) {
        over = true;
        lacks();
      }
    } else order.apply(this, args);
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
