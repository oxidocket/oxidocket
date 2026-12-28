// SPDX-License-Identifier: MPL-2.0

// Back leads to where you were reading. The browser would restore the position
// at once, but our screens load their content first and are short until then;
// so this remembers it for each history entry, and holds the place until the
// screen has settled or the reader takes over.

const STORE = 'oxidocket.scroll';
const MOST = 100;
/** Hold the place this long (ms): the screen may still be loading. After that a jump would only startle. */
const PATIENCE = 6000;
/** And this long once the text is in place: pictures and fonts still move it. */
const SETTLE = 1000;
const INPUT = ['wheel', 'touchstart', 'keydown', 'pointerdown'];

/** @param {any} win */
export function createScrollMemory(win) {
  /** @type {Map<string, number>} */
  let places = new Map();
  try {
    places = new Map(JSON.parse(win.sessionStorage.getItem(STORE) ?? '[]'));
  } catch {
    /* nothing remembered */
  }
  let entry = null;
  let goal = null;
  let until = 0;
  /** The screen has all it will have: go as far as it reaches. */
  let complete = false;
  /** It was reached, as of the last look. */
  let there = false;
  /** How high the document was then. */
  let height = 0;
  let frame = 0;

  const note = () => {
    if (entry === null || goal !== null) return;
    places.delete(entry); // the latest last
    places.set(entry, win.scrollY);
    if (places.size > MOST) places.delete(places.keys().next().value);
  };
  function settle() {
    if (goal === null) return;
    goal = null;
    win.cancelAnimationFrame(frame);
    INPUT.forEach((t) => win.removeEventListener(t, settle, true));
    note();
  }
  function hold() {
    const was = height;
    height = win.document.documentElement.scrollHeight;
    const end = height - win.innerHeight;
    const to = Math.min(goal, Math.max(0, end));
    const off = Math.abs(win.scrollY - goal) > 1;
    // Moved, and not because the screen changed, perhaps to a short one and back
    // since the last look: a scroll bar sends no input.
    if (there && off && height === was) return settle();
    // (`scrollY` can have a fraction, which the heights above do not.)
    there = goal - to < 1;
    if ((complete || there) && Math.abs(win.scrollY - to) > 1) win.scrollTo({ top: to, behavior: 'instant' });
    if (Date.now() > until) settle();
    else frame = win.requestAnimationFrame(hold);
  }
  const persist = () => {
    // Leaving before the place was reached: it is still the place.
    if (goal === null) note();
    try {
      win.sessionStorage.setItem(STORE, JSON.stringify([...places]));
    } catch {
      /* not remembered */
    }
  };

  return {
    /** Remember the place before the history moves on. */
    note,
    /** A history entry is on the screen now; `back`: it was before. @param {string} key @returns {boolean} whether it has a place to go to */
    arrive(key, { back = false } = {}) {
      // Not `settle`: where the last one stands now is not where it was read.
      if (goal !== null) {
        const left = goal;
        const was = entry;
        settle();
        places.set(was, left);
      }
      entry = key;
      if (!back || !places.has(key)) return false;
      goal = places.get(key);
      until = Date.now() + PATIENCE;
      complete = there = false;
      INPUT.forEach((t) => win.addEventListener(t, settle, true));
      hold();
      return true;
    },
    /** The text is in place now. */
    ready() {
      if (goal === null || complete) return;
      complete = true;
      until = Date.now() + SETTLE;
    },
    /** Whether it holds a place: nobody else should scroll. */
    holding: () => goal !== null,
    start() {
      win.addEventListener('scroll', note, { passive: true });
      win.addEventListener('pagehide', persist);
    },
    stop() {
      settle();
      win.removeEventListener('scroll', note, { passive: true });
      win.removeEventListener('pagehide', persist);
    },
  };
}
