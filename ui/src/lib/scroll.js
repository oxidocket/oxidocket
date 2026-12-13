// SPDX-License-Identifier: MPL-2.0

// Jumping to something on a page that is still loading (a comment deep
// link): content arriving above it pushes it down after the scroll. Keep it
// in view until the page settles or the reader scrolls themselves.

/**
 * Has the element drifted out of the middle of the viewport? A tall element
 * may start anywhere in the upper part.
 * @param {{ top: number, bottom: number }} rect
 * @param {number} viewport height
 */
export function offCentre({ top, bottom }, viewport) {
  const height = bottom - top;
  if (height > viewport / 2) return top < 0 || top > viewport / 3;
  return top < viewport / 4 || bottom > (viewport * 3) / 4;
}

/**
 * Scroll `el` to the centre and keep it there while the layout settles
 * (`settle` ms), unless the reader scrolls, types or clicks meanwhile.
 * @param {HTMLElement} el
 * @returns {() => void} stop keeping it in view
 */
export function keepInView(el, { settle = 2000, smooth = true } = {}) {
  el.scrollIntoView({ block: 'center', behavior: smooth ? 'smooth' : 'auto' });
  const recentre = () => {
    if (offCentre(el.getBoundingClientRect(), innerHeight)) el.scrollIntoView({ block: 'center', behavior: 'auto' });
  };
  const observer = new ResizeObserver(recentre);
  observer.observe(document.body);
  const ids = [setTimeout(recentre, 400), setTimeout(recentre, 1000)];
  const userEvents = ['wheel', 'touchstart', 'keydown', 'pointerdown'];
  const stop = () => {
    observer.disconnect();
    ids.forEach(clearTimeout);
    clearTimeout(end);
    userEvents.forEach((t) => removeEventListener(t, stop, true));
  };
  const end = setTimeout(stop, settle);
  userEvents.forEach((t) => addEventListener(t, stop, { capture: true, passive: true }));
  return stop;
}
