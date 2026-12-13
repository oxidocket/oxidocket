// SPDX-License-Identifier: MPL-2.0

// Theme preference handling. The preference ("dark" | "light" | "system") is
// stored server-side in /me/preferences and cached in localStorage so the
// pre-paint boot script (public/theme-boot.js) can apply it with no flash.

export const THEMES = /** @type {const} */ (['dark', 'light', 'system']);
export const STORAGE_KEY = 'oxidocket.theme';
const QUERY = '(prefers-color-scheme: light)';

export const normalize = (pref) => (THEMES.includes(pref) ? pref : 'dark');

/** @returns {'dark'|'light'} */
export function resolveTheme(pref, systemPrefersLight) {
  const p = normalize(pref);
  if (p === 'system') return systemPrefersLight ? 'light' : 'dark';
  return p;
}

export const nextTheme = (pref) => THEMES[(THEMES.indexOf(normalize(pref)) + 1) % THEMES.length];

export function readCached(storage = globalThis.localStorage) {
  try {
    return normalize(storage?.getItem(STORAGE_KEY));
  } catch {
    return 'dark';
  }
}

const systemLight = (matchMedia) => !!matchMedia?.(QUERY)?.matches;

/** Apply a preference to the document and cache it. Returns the resolved theme. */
export function applyTheme(
  pref,
  { doc = globalThis.document, storage = globalThis.localStorage, matchMedia = globalThis.matchMedia } = {},
) {
  const p = normalize(pref);
  const resolved = resolveTheme(p, systemLight(matchMedia));
  const root = doc.documentElement;
  root.dataset.theme = resolved;
  root.dataset.themePref = p;
  root.style.colorScheme = resolved;
  try {
    storage?.setItem(STORAGE_KEY, p);
  } catch {
    /* private mode or blocked storage: the server copy still wins on next load */
  }
  return resolved;
}

/** Call `cb('light'|'dark')` when the OS colour scheme changes. Returns an unsubscribe. */
export function watchSystem(cb, matchMedia = globalThis.matchMedia) {
  const mq = matchMedia?.(QUERY);
  if (!mq) return () => {};
  const handler = (e) => cb(e.matches ? 'light' : 'dark');
  mq.addEventListener('change', handler);
  return () => mq.removeEventListener('change', handler);
}
