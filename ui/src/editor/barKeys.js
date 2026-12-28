// SPDX-License-Identifier: MPL-2.0

/**
 * The keys of a toolbar (WAI-ARIA): one tab stop, arrows inside, Escape
 * leaves. Only the button used last is in the tab order, and that only while
 * `reachable` says so.
 * @param {() => HTMLElement} bar @param {() => void} leave @param {() => boolean} [reachable]
 */
export function barKeys(bar, leave, reachable = () => true) {
  let stop = 0;
  const stops = () => [...bar().querySelectorAll(':scope > button, :scope > .group > button')];
  /** To be called when the buttons change. */
  const refresh = () => {
    const all = stops();
    all.forEach((b, i) => (b.tabIndex = reachable() && i === Math.min(stop, all.length - 1) ? 0 : -1));
  };
  return {
    refresh,
    focus: () => (stops()[stop] ?? stops()[0])?.focus(),
    onfocusin: (e) => {
      stop = Math.max(0, stops().indexOf(e.target));
      refresh();
    },
    onkeydown: (e) => {
      const all = stops();
      const i = all.indexOf(document.activeElement);
      if (i < 0) return;
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        return leave();
      }
      const to = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: all.length - 1 }[e.key];
      if (to === undefined) return;
      e.preventDefault();
      all[(to + all.length) % all.length].focus();
    },
  };
}
