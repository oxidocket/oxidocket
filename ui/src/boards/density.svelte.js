// SPDX-License-Identifier: MPL-2.0

// Card density on boards: a per-viewer convenience, remembered in this
// browser (falls back to comfortable when storage is unavailable).

const KEY = 'oxidocket.board.density';

/** Row height (card plus gap) per density: columns virtualize and hit-test by row. */
export const ROW_HEIGHT = { comfortable: 104, compact: 48 };

function read() {
  try {
    return globalThis.localStorage?.getItem(KEY) === 'compact' ? 'compact' : 'comfortable';
  } catch {
    return 'comfortable';
  }
}

export const density = $state({
  value: /** @type {'comfortable'|'compact'} */ (read()),
  set(v) {
    density.value = v;
    try {
      globalThis.localStorage?.setItem(KEY, v);
    } catch {
      /* not remembered */
    }
  },
  toggle() {
    density.set(density.value === 'compact' ? 'comfortable' : 'compact');
  },
});
