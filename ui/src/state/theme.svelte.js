// SPDX-License-Identifier: MPL-2.0

// Theme state: applied instantly, cached locally (for the no-flash boot
// script) and saved to /me/preferences when signed in.
import { applyTheme, normalize, readCached, watchSystem } from '../lib/theme.js';

export const theme = $state({ pref: readCached(), resolved: /** @type {'dark'|'light'} */ ('dark') });

let persist = null;
/** Register how preferences are saved (set by the session module, avoiding an import cycle). */
export const onThemePersist = (fn) => (persist = fn);

function apply(pref, animate) {
  const root = document.documentElement;
  if (animate) root.classList.add('theme-transition');
  theme.pref = normalize(pref);
  theme.resolved = applyTheme(theme.pref);
  if (animate) setTimeout(() => root.classList.remove('theme-transition'), 320);
}

/** Change the theme because the user asked to. */
export function setTheme(pref) {
  apply(pref, true);
  persist?.(theme.pref);
}

/** Adopt the server's stored preference without writing it back. */
export function adoptTheme(pref) {
  if (normalize(pref) !== theme.pref) apply(pref, false);
}

export function initTheme() {
  apply(theme.pref, false);
  return watchSystem(() => theme.pref === 'system' && apply('system', true));
}

export const THEME_META = {
  dark: { label: 'Dark', icon: 'moon' },
  light: { label: 'Light', icon: 'sun' },
  system: { label: 'System', icon: 'monitor' },
};
