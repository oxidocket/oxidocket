// SPDX-License-Identifier: MPL-2.0

// A tiny History-API router. Pure matching logic plus a small controller that
// owns `popstate` and same-origin link clicks. Reactive state lives in
// `state/nav.svelte.js`; this module stays framework-free so it is testable.

/**
 * @typedef {{ path: string, name: string, [k: string]: any }} RouteDef
 * @typedef {{ route: RouteDef, params: Record<string, string|undefined> }} Match
 * @typedef {Match & { path: string, query: Record<string,string>, href: string, corrected: boolean }} Location
 */

const escape = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');

/**
 * Compile `/a/:b/:c?` into a regex with named keys. `*` matches anything, and a
 * last segment `*rest` the rest of the path, however deep, or nothing.
 */
export function compile(pattern) {
  if (pattern === '*') return { regex: /^.*$/, keys: [] };
  const keys = [];
  const body = pattern
    .split('/')
    .filter(Boolean)
    .map((seg) => {
      const m = /^([:*])(\w+)(\?)?$/.exec(seg);
      if (!m) return '/' + escape(seg);
      keys.push(m[2]);
      if (m[1] === '*') return '(?:/(.+?))?';
      return m[3] ? '(?:/([^/]+))?' : '/([^/]+)';
    })
    .join('');
  return { regex: new RegExp(`^${body}/?$`), keys };
}

const cache = new WeakMap();
function compiled(route) {
  if (!cache.has(route)) cache.set(route, compile(route.path));
  return cache.get(route);
}

function decode(s) {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

/** @returns {Match|null} */
export function matchRoute(routes, pathname) {
  for (const route of routes) {
    const { regex, keys } = compiled(route);
    const m = regex.exec(pathname);
    if (!m) continue;
    const params = {};
    keys.forEach((k, i) => (params[k] = m[i + 1] === undefined ? undefined : decode(m[i + 1])));
    return { route, params };
  }
  return null;
}

export function parseQuery(search) {
  return Object.fromEntries(new URLSearchParams(search));
}

/** A post-login redirect target: only same-origin app paths, never back to /login or the API. */
export function safeRedirect(next) {
  if (typeof next !== 'string' || !next.startsWith('/') || next.startsWith('//') || next.startsWith('/\\')) return '/';
  if (/^\/(login|api\/)/.test(next)) return '/';
  return next;
}

/** Should a click on this anchor become a client-side navigation? */
export function shouldIntercept(event, a, origin) {
  if (event.defaultPrevented || event.button !== 0) return false;
  if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return false;
  if (!a || a.origin !== origin) return false;
  if ((a.target && a.target !== '_self') || a.hasAttribute('download') || a.hasAttribute('data-native')) return false;
  return !a.pathname.startsWith('/api/');
}

/**
 * `guard(href)` may veto leaving the current page (unsaved edits): return
 * false to stay. Link clicks, `navigate` and back/forward consult it;
 * `navigate(href, { force: true })` skips it (after the user confirmed).
 * @param {RouteDef[]} routes
 * @param {{ win?: any, onChange: (loc: Location) => void, guard?: (href: string) => boolean }} opts
 */
export function createRouter(routes, { win = globalThis.window, onChange, guard }) {
  const resolve = () => {
    const { pathname, search, hash } = win.location;
    const m = matchRoute(routes, pathname) ?? { route: null, params: {} };
    return { ...m, path: pathname, query: parseQuery(search), href: pathname + search + hash };
  };
  let shown = null;
  const emit = (corrected = false) => {
    const loc = { ...resolve(), corrected };
    shown = loc.href;
    onChange(loc);
  };
  const allowed = (href) => !guard || guard(new URL(href, win.location.href).href.slice(win.location.origin.length));

  function navigate(href, { replace = false, scroll = true } = {}) {
    const url = new URL(href, win.location.href);
    const target = url.pathname + url.search + url.hash;
    const current = win.location.pathname + win.location.search + win.location.hash;
    if (target !== current) {
      win.history[replace ? 'replaceState' : 'pushState'](null, '', target);
      if (!url.hash && scroll) win.scrollTo?.(0, 0);
    }
    emit();
  }

  /**
   * What is shown has another path by now (a page was renamed): put it in the
   * address bar. Nobody goes anywhere, so there is no history entry, no
   * scrolling and no question about unsaved edits; query and fragment stay.
   */
  function correct(path) {
    const { pathname, search, hash } = win.location;
    if (path === pathname) return;
    win.history.replaceState(null, '', path + search + hash);
    emit(true);
  }

  /** `navigate`, unless the guard keeps the user where they are. */
  function go(href, opts = {}) {
    if (!opts.force && !allowed(href)) return;
    navigate(href, opts);
  }

  const onPop = () => {
    const now = win.location.pathname + win.location.search + win.location.hash;
    if (shown && now !== shown && !allowed(now)) {
      // Undo the history step; the guard decides whether to come back here.
      win.history.pushState(null, '', shown);
      return;
    }
    emit();
  };
  const onClick = (event) => {
    const a = event.target?.closest?.('a[href]');
    if (!shouldIntercept(event, a, win.location.origin)) return;
    event.preventDefault();
    go(a.href);
  };

  return {
    navigate: go,
    correct,
    resolve,
    start() {
      win.addEventListener('popstate', onPop);
      win.addEventListener('click', onClick);
      emit();
    },
    stop() {
      win.removeEventListener('popstate', onPop);
      win.removeEventListener('click', onClick);
    },
  };
}
