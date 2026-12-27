// SPDX-License-Identifier: MPL-2.0

// The canvases that are open in the worker that draws, and how many pixels they
// have together. PDF.js makes one more for each group, mask, pattern and image,
// inside of each other as deep as a file says, and has no limit. It gives them
// back by making them empty, and forgets some when a page is stopped.
const { OffscreenCanvas } = self;

/**
 * What a canvas costs, in pixels. However small it is, Chromium takes 17 KB for
 * it and WebKit 58, and a page can have a hundred thousand.
 */
const LEAST = 8192;
export const priceOf = ({ width, height }) => width * height && Math.max(LEAST, width * height);
/** The price of each. @type {Map<OffscreenCanvas, number>} */
const open = new Map();
let used = 0;
let room = Infinity;
let onfull = () => {};
/** All that do not fit are this one, with a single pixel. */
let spare = null;

/** From now on there is room for `pixels`. `full` is called for each canvas that does not fit. */
export function giveRoom(pixels, full) {
  room = pixels;
  onfull = full;
}

/** Give all of them back. */
export function emptyCanvases() {
  for (const canvas of [...open.keys()]) canvas.width = 0;
  spare = null;
}

function fits(width, height, before = 0) {
  if (!(used - before + priceOf({ width, height }) > room)) return true;
  onfull();
  return false;
}
function count(canvas) {
  const price = priceOf(canvas);
  used += price - (open.get(canvas) ?? 0);
  if (price) open.set(canvas, price);
  else open.delete(canvas);
}

self.OffscreenCanvas = class extends OffscreenCanvas {
  constructor(width, height) {
    if (fits(width, height)) {
      super(width, height);
      count(this);
    } else {
      if (spare) return spare;
      super(1, 1);
      spare = this;
    }
  }
  get width() {
    return super.width;
  }
  set width(width) {
    if (this === spare) return;
    super.width = fits(width, this.height, open.get(this)) ? width : 1;
    count(this);
  }
  get height() {
    return super.height;
  }
  set height(height) {
    if (this === spare) return;
    super.height = fits(this.width, height, open.get(this)) ? height : 1;
    count(this);
  }
};
