// SPDX-License-Identifier: MPL-2.0

// Part of the worker that draws. A browser may only write down what is to be
// drawn, and do it later in another process. A small file can order minutes of
// work that way in a moment, and whoever then needs the picture waits for all
// of it: in WebKit that was the page itself, for 15 seconds, when no graphics
// processor drew. So the worker
// never gets far ahead of the drawing: after some orders it reads a pixel,
// which waits until they are done.
const ORDERS = ['stroke', 'fill', 'fillRect', 'strokeRect', 'fillText', 'strokeText', 'drawImage', 'putImageData', 'clip'];
/** Milliseconds: a wait is to be shorter than `LONG`, and is worth it from `SHORT` on. */
const [SHORT, LONG] = [5, 40];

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

const context = OffscreenCanvasRenderingContext2D.prototype;
for (const name of ORDERS) {
  const order = context[name];
  context[name] = function (...args) {
    order.apply(this, args);
    if (++orders >= most) catchUp(this);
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
