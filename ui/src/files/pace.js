// SPDX-License-Identifier: MPL-2.0

// What drawing may cost, in the worker that draws. A browser may only write
// down what is to be drawn, and do it later in another process. A small file
// can order minutes of work that way in a moment, and whoever then needs the
// picture waits for all of it: in WebKit that was the page itself, for 15
// seconds, when no graphics processor drew. So the worker never gets far ahead
// of the drawing: after some orders it reads a pixel, which waits until they
// are done.
//
// Dashes finer than a pixel are drawn as the solid line that they look like.
// All others are drawn as they are, or left out when there are too many, and
// the page says so.
import { emptyCanvases, giveRoom, priceOf } from './canvases.js';

const ORDERS = ['stroke', 'fill', 'fillRect', 'fillText', 'strokeText', 'drawImage', 'putImageData', 'clip'];
/** Milliseconds: a wait is to be shorter than `LONG`, and is worth it from `SHORT` on. */
const [SHORT, LONG] = [5, 40];
/** The part of a long wait for which nothing is ordered after it. */
const REST = 1 / 8;
/**
 * What an order costs WebKit, in microseconds, by everything that it is given.
 * Measured on a Mac; docs/ARCHITECTURE.md has the table and how to repeat it.
 * What is not here costs the same whatever its numbers are, or is limited.
 */
const PRICE = {
  /** A corner of a path. */
  corner: { stroke: 0.25, fill: 0.08, clip: 0.08 },
  /** Each time that a line crosses the page, and how much more when it is curved. For each `wide` pixels of its width, a stroke costs that again. */
  crossing: 4.5,
  bent: 1.6,
  wide: 300,
  /** The same for an area that is filled or clips: each edge costs as much more as there are others. */
  edge: 0.0425,
  round: 0.7,
  /** An edge along a side of the page crosses only the slanted ones. When it is filled, it costs so much by itself. */
  level: 30,
  /** Any clip, and a pixel of the page for one that has more corners than a box: the browser makes a mask of it. */
  clip: 50,
  mask: 0.0008,
  /** A dash and its gap. On a curve it costs as much as `dashBent` of them, and for each `dashWide` pixels of its width as one more. */
  dash: 0.75,
  dashBent: 8,
  dashWide: 100,
  /** A pixel of an image, and a piece that a pattern covers the page with. */
  pixel: 0.0008,
  tile: 0.07,
};
/** Pixels from corner to corner of the canvas on which this was measured. On a larger one, all that crosses it costs more. */
const ACROSS = 1846;
/** Corners of a box, with the way to its first one and back. */
const BOX = 6;
/** So much counts as another order that is waited for. */
const AN_ORDER = 128;
/** The most for one order, which nothing can interrupt, and for all dashed lines of a page. A grid of a millimeter has 125,000 dots. */
const [MOST_AT_ONCE, MOST_DASHED] = [250_000, 5_000_000];
/** A page that costs more needs the permit: `drawQueue.js`. */
const CHEAP = 100_000;
/** Pixels of the canvas: a dash and its gap together, below which nobody sees them. */
const FINEST = 1;
/** Longer than any page, and still a number when a browser that keeps 32 bits adds some of them. */
const LONGEST_DASH = 1e30;
/** Lengths in the pattern of a line. Chosen, not measured: we had no files from drawing programs. */
const MOST_ENTRIES = 1000;
/** How many times larger than its font a letter may be drawn: beyond that, WebKit stops for seconds. PDF.js makes fonts 100 pixels high at most. */
const LARGEST_LETTER = 10_000;
/** The edge of a letter is about so many times as long as the letter is high. */
const AROUND = 5;

/** Milliseconds for one order of the document, which PDF.js draws without a break. It can hold thousands: the tile of a pattern does. Nobody else gets a turn meanwhile. */
const LONGEST_ORDER = 3000;

let most = 32;
let orders = 0;
/** The price of what was ordered since the last wait. */
let owed = 0;
/** What was drawn on last. */
let latest = null;
/** When PDF.js went on drawing, and whether that is too long ago. */
let began = 0;
let late = false;

/** Wait until everything is drawn. */
function catchUp(context) {
  orders = owed = 0;
  if (!context?.canvas.width || !context.canvas.height) return;
  const asked = performance.now();
  context.getImageData(0, 0, 1, 1);
  const took = performance.now() - asked;
  // To show a frame, the tab needs many short turns in the process that draws, and between orders that follow each other closely it gets one. Here it gets all.
  if (took > LONG) for (const until = performance.now() + took * REST; performance.now() < until; );
  // Without the permit, a page is cheap. What takes long then is the page of someone else, and each further wait would be another turn behind it.
  if (took > LONG && permit) most = Math.max(1, most >> 1);
  else if (took < SHORT || !permit) most = Math.min(4096, most * 2);
  late = performance.now() - began > LONGEST_ORDER;
}

// ---- copies ----------------------------------------------------------------
// WebKit copies a canvas that is drawn on another one, and keeps the copy until
// the other one is drawn, also when the first is given back or used again. 200
// masks of 16 megapixels in a row took over 5 GB. Only reading from the canvas
// that they were drawn on ends that.
/** The price of the copies since the last wait for them, and what they were drawn on. */
let copied = 0;
let mostCopied = Infinity;
/** @type {Set<OffscreenCanvasRenderingContext2D>} */
const holding = new Set();
function copies(context, canvas) {
  copied += priceOf(canvas);
  holding.add(context);
  if (copied <= mostCopied) return;
  const all = [...holding];
  forgetCopies();
  all.forEach(catchUp);
}
function forgetCopies() {
  copied = 0;
  holding.clear();
}
// ---- the budget of the page ------------------------------------------------
/** The page tells which drawing begins and ends, whether it may be costly, and how much room its canvases have. `lacks`, `costly` and `large` answer with that. */
let drawing = null;
let permit = true;
let spent = 0;
let dashed = 0;
let over = false;
let said = false;
function lacks() {
  if (!said) self.postMessage({ lacks: drawing });
  said = true;
}
/** Take `price` from the budget. However quick all before it was, several orders together are not to cost more than one may. False: there is none left, and the page is drawn again later. */
function pay(context, price) {
  spent += price;
  if (!permit && spent > CHEAP) {
    over = true;
    self.postMessage({ costly: drawing });
    return false;
  }
  if (owed && owed + price > MOST_AT_ONCE) catchUp(context);
  owed += price;
  orders += price / AN_ORDER;
  return true;
}
self.addEventListener('message', ({ data }) => {
  goOn();
  if (data?.hold !== undefined) hold(data.hold);
  if (data?.go !== undefined) {
    permit = true;
    release();
  }
  if (data?.drawing === undefined && data?.ended !== drawing) return;
  release();
  emptyCanvases();
  forgetCopies();
  ({ drawing = null, permit = true } = data);
  spent = dashed = 0;
  said = false;
  // Nothing is drawn between two pages.
  over = drawing === null;
  const room = over ? 0 : data.room ?? Infinity;
  mostCopied = room;
  giveRoom(room, () => {
    if (over) return;
    over = true;
    // With more room, it is drawn again. One that had it ends here.
    data.large ? lacks() : self.postMessage({ large: drawing });
  });
});

// ---- taking turns ----------------------------------------------------------
// PDF.js draws for 15 ms, sends itself a message, and goes on when that arrives.
// While others have their turn, the message is kept. All that is drawn stays.
/** @type {(() => void)[]|null} */
let kept = null;
function goOn() {
  began = performance.now();
  late = false;
}
/** Messages arrive only between two portions, so nothing is being drawn once all orders are carried out. */
function hold(number) {
  kept = [];
  catchUp(latest);
  self.postMessage({ held: number });
}
function release() {
  const messages = kept ?? [];
  kept = null;
  for (const send of messages) send();
}
const { MessageChannel } = self;
self.MessageChannel = class extends MessageChannel {
  constructor() {
    super();
    const { port2 } = this;
    const post = port2.postMessage;
    port2.postMessage = (...message) => {
      const send = () => {
        goOn();
        post.apply(port2, message);
      };
      kept ? kept.push(send) : send();
    };
  }
};

// ---- how long a path is ----------------------------------------------------
/** `curved`: how much of the length is not straight, `level`: how much is along one of the axes. `start`: where closing the path leads back to.
 * @type {WeakMap<Path2D, { corners: number, length: number, curved: number, level: number, x: number, y: number, start: number[] }>} */
const sizes = new WeakMap();
const sizeOf = (path) => {
  let size = sizes.get(path);
  if (!size) sizes.set(path, (size = { corners: 0, length: 0, curved: 0, level: 0, x: 0, y: 0, start: [0, 0] }));
  return size;
};
/** The line from where the path is to `(x, y)`. */
function goTo(size, x, y) {
  const length = Math.hypot(x - size.x, y - size.y);
  if (x === size.x || y === size.y) size.level += length;
  size.length += length;
  [size.x, size.y] = [x, y];
}
/** Whether what is along an axis still is when this has turned it. */
const keepsLevel = ({ a = 1, b = 0, c = 0, d = 1 }) => (!b && !c) || (!a && !d);
/** The canvas ignores a point that has no place. */
const placed = (points) => points.every(Number.isFinite);
/** For each way to draw a line: where in its arguments the points are. All of them make it longer. */
for (const [name, points] of [['moveTo', 1], ['lineTo', 1], ['quadraticCurveTo', 2], ['bezierCurveTo', 3]]) {
  const order = Path2D.prototype[name];
  Path2D.prototype[name] = function (...args) {
    if (!placed(args)) return;
    const size = sizeOf(this);
    size.corners++;
    if (name === 'lineTo') {
      goTo(size, ...args);
      return order.apply(this, args);
    }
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
  goTo(size, ...size.start);
  return closePath.call(this);
};
Path2D.prototype.rect = function (x, y, width, height) {
  if (!placed([x, y, width, height])) return;
  const size = sizeOf(this);
  size.corners += 4;
  const around = 2 * (Math.abs(width) + Math.abs(height));
  size.length += around;
  size.level += around;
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
  if (!matrix || keepsLevel(matrix)) size.level += more.level * scale;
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

/** Stroke a dashed path or letters, or what it looks like. `solid`: what it costs without the dashes. */
function strokeDashed(context, stroke, args, pattern, period, solid) {
  const scale = scaleOf(context.getTransform());
  if (period * scale >= FINEST) {
    const { length, curved } = lengthOf(context, args);
    const wider = 1 + (context.lineWidth * scale) / PRICE.dashWide;
    const dashes = ((length * wider + curved * (PRICE.dashBent - 1)) / period) * (pattern.length / 2);
    const price = dashes * PRICE.dash;
    if (!(solid + price <= MOST_AT_ONCE && dashed + price <= MOST_DASHED)) return lacks();
    dashed += price;
    if (pay(context, price)) stroke.apply(context, args);
    return;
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
    if (late) return lacks();
    latest = this;
    let price = 0;
    const [what] = args;
    if (what instanceof Path2D && PRICE.corner[name]) {
      const { corners, length, curved, level } = sizeOf(what);
      const transform = this.getTransform();
      const scale = scaleOf(transform);
      // However long a line is, it crosses the page once, and a curve at most three times.
      const across = Math.hypot(this.canvas.width, this.canvas.height);
      const crossings = Math.min(3 * corners, (length * scale) / across);
      const larger = Math.max(1, across / ACROSS);
      const bent = curved / length || 0;
      price = corners * PRICE.corner[name];
      if (name === 'stroke') price += crossings * PRICE.crossing * larger * (1 + bent * PRICE.bent) * (1 + (this.lineWidth * scale) / PRICE.wide);
      else {
        const cheap = name === 'fill' && keepsLevel(transform) ? (crossings * level) / length || 0 : 0;
        price += (((crossings * (1 + bent * PRICE.round)) ** 2 - cheap ** 2) * PRICE.edge + cheap * PRICE.level) * larger;
      }
      if (name === 'clip') price += PRICE.clip + (corners > BOX ? this.canvas.width * this.canvas.height * PRICE.mask : 0);
      if (!(price <= MOST_AT_ONCE)) {
        lacks();
        // Without its frame, the rest would cover the page.
        if (name === 'clip') over = true;
        return;
      }
    } else if (name === 'drawImage') price += what.width * what.height * PRICE.pixel;
    if (name.endsWith('Text') && !(scaleOf(this.getTransform()) <= LARGEST_LETTER)) return lacks();
    const pattern = name.startsWith('stroke') ? this.getLineDash() : [];
    if (pattern.length > MOST_ENTRIES) return lacks();
    const period = pattern.reduce((a, b) => a + b, 0);
    if (period) {
      // WebKit counts the dashes before the beginning one by one, for seconds when there are billions.
      const phase = this.lineDashOffset % period || 0;
      this.lineDashOffset = phase < 0 ? phase + period : phase;
    }
    if (!pay(this, price)) return;
    if (period) strokeDashed(this, order, args, pattern, period, price);
    else order.apply(this, args);
    if (name === 'drawImage' && what instanceof OffscreenCanvas) copies(this, what);
    if (++orders >= most) catchUp(this);
  };
}

const { setLineDash, createPattern } = context;
context.setLineDash = function (pattern) {
  setLineDash.call(this, pattern.map((part) => Math.min(part, LONGEST_DASH)));
};
context.createPattern = function (tile, repeat) {
  // PDF.js makes one for each order that it is for.
  if (repeat === 'repeat') pay(this, ((this.canvas.width * this.canvas.height) / Math.max(1, tile.width * tile.height)) * PRICE.tile);
  // It keeps a copy of the tile until the garbage is collected, and Chromium does not count that: 1000 of them took over 4 GB.
  // This has the same size, is never written to, and is garbage at once. So it comes sooner.
  new ArrayBuffer(tile.width * tile.height * 4);
  const pattern = createPattern.call(this, tile, repeat);
  copies(this, tile);
  return pattern;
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
