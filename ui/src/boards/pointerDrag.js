// SPDX-License-Identifier: MPL-2.0

// Pointer dragging for boards and the backlog: mouse and pen start after a
// few pixels, touch after a long press (a swipe still scrolls). While
// dragging, areas under the pointer scroll when it nears their edges, and
// the click that ends a drag is swallowed. What a drag means is up to the
// caller (`begin`, `over`, `drop`, `cancel`).

const EDGE = 64;
const speed = (d) => Math.ceil(((EDGE - Math.max(0, d)) / EDGE) * 18);

/**
 * @param {{ item: (target: Element) => Element|null, enabled: () => boolean,
 *           begin: (el: Element, geo: { x: number, y: number, dx: number, dy: number, width: number, height: number }) => boolean,
 *           over: (x: number, y: number) => void, drop: () => void, cancel: () => void,
 *           scrollables: (x: number, y: number) => Element[] }} opts
 */
export function createPointerDrag({ item, enabled, begin, over, drop, cancel, scrollables }) {
  let pending = null;
  let active = false;
  let swallow = false;
  let raf = 0;
  let last = { x: 0, y: 0 };

  const preventTouch = (e) => e.preventDefault();

  function start(x, y) {
    const p = pending;
    pending = null;
    if (!p) return;
    clearTimeout(p.timer);
    if (!begin(p.el, { x, y, dx: p.dx, dy: p.dy, width: p.width, height: p.height })) return stop();
    active = true;
    window.addEventListener('touchmove', preventTouch, { passive: false });
    document.documentElement.classList.add('board-dragging');
    over(x, y);
    raf = requestAnimationFrame(autoscroll);
  }

  function onMove(e) {
    last = { x: e.clientX, y: e.clientY };
    if (pending) {
      const far = Math.hypot(e.clientX - pending.x, e.clientY - pending.y) > (pending.type === 'touch' ? 10 : 5);
      if (far && pending.type === 'touch') return stop(); // a swipe: let it scroll
      if (far) start(e.clientX, e.clientY);
      return;
    }
    if (active) over(e.clientX, e.clientY);
  }

  function onUp() {
    const was = active;
    stop();
    if (was) {
      swallow = true;
      setTimeout(() => (swallow = false), 0);
      drop();
    }
  }

  function onCancel() {
    const was = active;
    stop();
    if (was) cancel();
  }

  function stop() {
    if (pending) clearTimeout(pending.timer);
    pending = null;
    active = false;
    cancelAnimationFrame(raf);
    window.removeEventListener('pointermove', onMove);
    window.removeEventListener('pointerup', onUp);
    window.removeEventListener('pointercancel', onCancel);
    window.removeEventListener('touchmove', preventTouch);
    document.documentElement.classList.remove('board-dragging');
  }

  function autoscroll() {
    if (!active) return;
    let moved = false;
    for (const el of scrollables(last.x, last.y)) {
      const r = el.getBoundingClientRect();
      if (el.scrollWidth > el.clientWidth) {
        if (last.x < r.left + EDGE && el.scrollLeft > 0) (el.scrollLeft -= speed(last.x - r.left)), (moved = true);
        else if (last.x > r.right - EDGE && el.scrollLeft < el.scrollWidth - el.clientWidth) (el.scrollLeft += speed(r.right - last.x)), (moved = true);
      }
      if (el.scrollHeight > el.clientHeight) {
        if (last.y < r.top + EDGE && el.scrollTop > 0) (el.scrollTop -= speed(last.y - r.top)), (moved = true);
        else if (last.y > r.bottom - EDGE && el.scrollTop < el.scrollHeight - el.clientHeight) (el.scrollTop += speed(r.bottom - last.y)), (moved = true);
      }
    }
    if (moved) over(last.x, last.y);
    raf = requestAnimationFrame(autoscroll);
  }

  return {
    /** Wire to the container's `onpointerdown`. */
    pointerdown(e) {
      if (e.button !== 0 || active || !enabled()) return;
      const el = item(e.target);
      if (!el) return;
      const rect = el.getBoundingClientRect();
      pending = { el, x: e.clientX, y: e.clientY, dx: e.clientX - rect.left, dy: e.clientY - rect.top, width: rect.width, height: rect.height, type: e.pointerType, timer: 0 };
      if (e.pointerType === 'touch') pending.timer = setTimeout(() => pending && start(pending.x, pending.y), 260);
      window.addEventListener('pointermove', onMove);
      window.addEventListener('pointerup', onUp);
      window.addEventListener('pointercancel', onCancel);
    },
    /** True right after a drag ended: the click it causes is not a click. */
    swallowClick: () => swallow,
    get active() {
      return active;
    },
    destroy: stop,
  };
}

/** The scrollable ancestors of the element under a point (for auto-scroll). */
export function scrollablesAt(x, y, root) {
  const out = [];
  for (let el = document.elementFromPoint(x, y); el && el !== document.body; el = el.parentElement) {
    const s = getComputedStyle(el);
    if (/(auto|scroll)/.test(s.overflowY + s.overflowX)) out.push(el);
    if (el === root) break;
  }
  if (root && !out.includes(root)) out.push(root);
  return out;
}
