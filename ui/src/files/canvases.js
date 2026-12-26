// SPDX-License-Identifier: MPL-2.0

// The canvases that are open in the worker that draws, and how many pixels they
// have together. PDF.js makes one more for each group, mask, pattern and image,
// inside of each other as deep as a file says, and has no limit. It gives them
// back by making them empty, and forgets some when a page is stopped.
const { OffscreenCanvas } = self;

/** The pixels of each. @type {Map<OffscreenCanvas, number>} */
const open = new Map();
let used = 0;
let room = Infinity;
let onfull = () => {};

/** From now on there is room for `pixels`. `full` is called for each canvas that does not fit. */
export function giveRoom(pixels, full) {
  room = pixels;
  onfull = full;
}

/** Give all of them back. */
export function emptyCanvases() {
  for (const canvas of [...open.keys()]) canvas.width = 0;
}

function fits(width, height, before = 0) {
  if (!(used - before + width * height > room)) return true;
  onfull();
  return false;
}
function count(canvas) {
  const pixels = canvas.width * canvas.height;
  used += pixels - (open.get(canvas) ?? 0);
  // PDF.js keeps some of a single pixel for good.
  if (pixels > 1) open.set(canvas, pixels);
  else {
    used -= pixels;
    open.delete(canvas);
  }
}

/** One that does not fit has a single pixel instead. */
self.OffscreenCanvas = class extends OffscreenCanvas {
  constructor(width, height) {
    super(...(fits(width, height) ? [width, height] : [1, 1]));
    count(this);
  }
  get width() {
    return super.width;
  }
  set width(width) {
    super.width = fits(width, this.height, open.get(this)) ? width : 1;
    count(this);
  }
  get height() {
    return super.height;
  }
  set height(height) {
    super.height = fits(this.width, height, open.get(this)) ? height : 1;
    count(this);
  }
};
