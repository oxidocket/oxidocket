// SPDX-License-Identifier: MPL-2.0

// The last final tab title per path, kept for this tab (sessionStorage), so a
// reload shows the right title from the first frame: public/theme-boot.js
// reads it before the app loads. Forgotten on sign-out.

export const TITLES_KEY = 'oxidocket.titles';
const MAX = 40;

const session = () => (typeof sessionStorage === 'undefined' ? null : sessionStorage);

function read(storage) {
  try {
    const all = JSON.parse(storage?.getItem(TITLES_KEY) ?? '{}');
    return all && typeof all === 'object' && !Array.isArray(all) ? all : {};
  } catch {
    return {};
  }
}

/** @returns {string|null} */
export function cachedTitle(path, storage = session()) {
  const t = read(storage)[path];
  return typeof t === 'string' ? t : null;
}

export function rememberTitle(path, title, storage = session()) {
  const all = read(storage);
  delete all[path];
  all[path] = title;
  const keys = Object.keys(all);
  for (const k of keys.slice(0, Math.max(0, keys.length - MAX))) delete all[k];
  try {
    storage?.setItem(TITLES_KEY, JSON.stringify(all));
  } catch {
    /* storage blocked or full: reloads show the instance name first */
  }
}

export function forgetTitles(storage = session()) {
  try {
    storage?.removeItem(TITLES_KEY);
  } catch {
    /* nothing to forget */
  }
}
