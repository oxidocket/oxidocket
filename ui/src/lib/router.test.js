// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it, vi } from 'vitest';
import { compile, matchRoute, parseQuery, safeRedirect, shouldIntercept, createRouter } from './router.js';

const routes = [
  { path: '/', name: 'home' },
  { path: '/projects', name: 'projects' },
  { path: '/projects/:key', name: 'project' },
  { path: '/settings/:tab?', name: 'settings' },
  { path: '*', name: 'notFound' },
];

describe('compile', () => {
  it('matches static paths exactly', () => {
    const { regex } = compile('/projects');
    expect(regex.test('/projects')).toBe(true);
    expect(regex.test('/projects/')).toBe(true);
    expect(regex.test('/projectsx')).toBe(false);
  });

  it('captures named params', () => {
    const { regex, keys } = compile('/projects/:key');
    expect(keys).toEqual(['key']);
    expect('/projects/OXI'.match(regex)[1]).toBe('OXI');
  });

  it('supports optional params', () => {
    const { regex } = compile('/settings/:tab?');
    expect(regex.test('/settings')).toBe(true);
    expect(regex.test('/settings/tokens')).toBe(true);
  });

  it('takes a path of any depth, or none, as the last param', () => {
    const deep = [{ path: '/projects/:key/pages/*path', name: 'page' }];
    const path = (p) => matchRoute(deep, p)?.params.path;
    expect(path('/projects/OXI/pages/guides/admin/install-k7m2qx9a')).toBe('guides/admin/install-k7m2qx9a');
    expect(path('/projects/OXI/pages/caf%C3%A9/')).toBe('café');
    expect(matchRoute(deep, '/projects/OXI/pages')).toMatchObject({ params: { key: 'OXI', path: undefined } });
    expect(matchRoute(deep, '/projects/OXI/pagesx')).toBeNull();
  });

  it('escapes regex metacharacters in static segments', () => {
    expect(compile('/a.b').regex.test('/axb')).toBe(false);
  });
});

describe('matchRoute', () => {
  it('returns the first matching route with decoded params', () => {
    const m = matchRoute(routes, '/projects/A%20B');
    expect(m.route.name).toBe('project');
    expect(m.params).toEqual({ key: 'A B' });
  });

  it('leaves optional params undefined', () => {
    expect(matchRoute(routes, '/settings').params).toEqual({ tab: undefined });
  });

  it('falls back to the wildcard', () => {
    expect(matchRoute(routes, '/nope/deep').route.name).toBe('notFound');
  });

  it('returns null without a wildcard', () => {
    expect(matchRoute(routes.slice(0, 2), '/nope')).toBeNull();
  });

  it('does not throw on malformed escapes', () => {
    expect(matchRoute(routes, '/projects/%E0%A4%A').params.key).toBe('%E0%A4%A');
  });
});

describe('safeRedirect', () => {
  it('keeps same-origin app paths', () => {
    expect(safeRedirect('/projects/OXI?tab=1')).toBe('/projects/OXI?tab=1');
  });
  it.each([undefined, '', 'https://evil.test', '//evil.test', '/\\evil.test', 'javascript:alert(1)', '/login', '/login?next=/x', '/api/v1/me'])(
    'rejects %s',
    (v) => {
      expect(safeRedirect(v)).toBe('/');
    },
  );
});

describe('parseQuery', () => {
  it('parses a search string into an object', () => {
    expect(parseQuery('?a=1&b=two%20words')).toEqual({ a: '1', b: 'two words' });
    expect(parseQuery('')).toEqual({});
  });
});

function clickEvent(overrides = {}) {
  return { button: 0, metaKey: false, ctrlKey: false, shiftKey: false, altKey: false, defaultPrevented: false, ...overrides };
}
function anchor(href, attrs = {}) {
  const url = new URL(href, 'http://app.test');
  return {
    href: url.href,
    origin: url.origin,
    pathname: url.pathname,
    target: attrs.target ?? '',
    hasAttribute: (n) => n in attrs,
    getAttribute: (n) => attrs[n] ?? null,
  };
}

describe('shouldIntercept', () => {
  const origin = 'http://app.test';
  it('intercepts plain same-origin left clicks', () => {
    expect(shouldIntercept(clickEvent(), anchor('/projects'), origin)).toBe(true);
  });
  it.each([
    ['modifier keys', clickEvent({ metaKey: true }), anchor('/p')],
    ['ctrl', clickEvent({ ctrlKey: true }), anchor('/p')],
    ['middle button', clickEvent({ button: 1 }), anchor('/p')],
    ['already handled', clickEvent({ defaultPrevented: true }), anchor('/p')],
    ['other origin', clickEvent(), anchor('https://example.com/p')],
    ['target blank', clickEvent(), anchor('/p', { target: '_blank' })],
    ['download', clickEvent(), anchor('/p', { download: '' })],
    ['opt-out', clickEvent(), anchor('/p', { 'data-native': '' })],
    ['api paths', clickEvent(), anchor('/api/v1/openapi.json')],
  ])('ignores %s', (_n, ev, a) => {
    expect(shouldIntercept(ev, a, origin)).toBe(false);
  });
});

describe('a link in a text that is being written', () => {
  const inside = (selector) => Object.assign(anchor('/p/x'), { closest: (s) => (s === 'a[href]' ? inside(selector) : s.includes(selector) ? {} : null) });
  it.each(['[contenteditable="true"]', '[role="textbox"]'])('takes nobody away (%s)', (selector) => {
    const a = inside(selector);
    expect(shouldIntercept(clickEvent(), a, 'http://app.test')).toBe(false);
    const win = fakeWindow('/');
    createRouter(routes, { win, onChange: vi.fn() }).start();
    const click = (more) => {
      const e = clickEvent({ target: a, preventDefault: vi.fn(), ...more });
      win.fire('click', e);
      return e.preventDefault.mock.calls.length > 0;
    };
    // Nor does the browser.
    expect(click()).toBe(true);
    expect(click({ metaKey: true })).toBe(false);
    expect(click({ ctrlKey: true })).toBe(false);
    expect(win.history.pushState).not.toHaveBeenCalled();
  });
});

function fakeWindow(path = '/') {
  const listeners = {};
  const url = new URL(path, 'http://app.test');
  const win = {
    location: url,
    history: {
      pushState: vi.fn((_s, _t, href) => Object.assign(win, { location: new URL(href, url) })),
      replaceState: vi.fn((_s, _t, href) => Object.assign(win, { location: new URL(href, url) })),
    },
    addEventListener: (t, f) => (listeners[t] = f),
    removeEventListener: (t) => delete listeners[t],
    scrollTo: vi.fn(),
    fire: (t, ev) => listeners[t]?.(ev),
    listeners,
  };
  return win;
}

describe('createRouter', () => {
  it('emits the current route on start', () => {
    const onChange = vi.fn();
    const win = fakeWindow('/projects/OXI?tab=x');
    createRouter(routes, { win, onChange }).start();
    expect(onChange).toHaveBeenCalledWith(
      expect.objectContaining({ path: '/projects/OXI', params: { key: 'OXI' }, query: { tab: 'x' } }),
    );
  });

  it('navigate pushes history and emits', () => {
    const onChange = vi.fn();
    const win = fakeWindow('/');
    const r = createRouter(routes, { win, onChange });
    r.start();
    r.navigate('/projects');
    expect(win.history.pushState).toHaveBeenCalledWith(expect.objectContaining({ from: '/' }), '', '/projects');
    expect(onChange.mock.lastCall[0].route.name).toBe('projects');
  });

  it('navigate with replace uses replaceState', () => {
    const win = fakeWindow('/');
    const r = createRouter(routes, { win, onChange: () => {} });
    r.navigate('/settings', { replace: true });
    expect(win.history.replaceState).toHaveBeenCalled();
    expect(win.history.pushState).not.toHaveBeenCalled();
  });

  it('scrolls to the top unless asked not to (query-only updates like filters)', () => {
    const win = fakeWindow('/');
    const r = createRouter(routes, { win, onChange: () => {} });
    r.navigate('/projects');
    expect(win.scrollTo).toHaveBeenCalledTimes(1);
    r.navigate('/projects?q=x', { replace: true, scroll: false });
    expect(win.scrollTo).toHaveBeenCalledTimes(1);
  });

  it('does not push when navigating to the current URL', () => {
    const win = fakeWindow('/projects');
    const r = createRouter(routes, { win, onChange: () => {} });
    r.navigate('/projects');
    expect(win.history.pushState).not.toHaveBeenCalled();
  });

  it('reacts to popstate and stops listening on stop', () => {
    const onChange = vi.fn();
    const win = fakeWindow('/');
    const r = createRouter(routes, { win, onChange });
    r.start();
    win.location = new URL('http://app.test/projects');
    win.fire('popstate', {});
    expect(onChange.mock.lastCall[0].route.name).toBe('projects');
    r.stop();
    expect(win.listeners.popstate).toBeUndefined();
  });

  it('intercepts link clicks via the document click listener', () => {
    const onChange = vi.fn();
    const win = fakeWindow('/');
    const a = anchor('/projects');
    const ev = { ...clickEvent(), target: { closest: () => a }, preventDefault: vi.fn() };
    createRouter(routes, { win, onChange }).start();
    win.fire('click', ev);
    expect(ev.preventDefault).toHaveBeenCalled();
    expect(onChange.mock.lastCall[0].route.name).toBe('projects');
  });
});

describe('correcting an address', () => {
  const start = (path, guard) => {
    const dom = { location: null, scrollTo: vi.fn(), addEventListener() {}, removeEventListener() {} };
    const at = (href) => (dom.location = new URL(href, 'https://x.test'));
    at(path);
    dom.history = { pushState: vi.fn((_, __, href) => at(href)), replaceState: vi.fn((_, __, href) => at(href)) };
    const seen = [];
    const router = createRouter([{ path: '/p/:id', name: 'page' }, { path: '/projects/:key/pages/*path', name: 'page' }], { win: dom, onChange: (loc) => seen.push(loc), guard });
    router.start();
    return { dom, router, seen };
  };

  it('replaces the path alone: no history, no scrolling, and the query and fragment stay', () => {
    const { dom, router, seen } = start('/p/k7m2qx9a?view=history#install');
    router.correct('/projects/OXI/pages/guide-k7m2qx9a');
    expect(dom.location.href).toBe('https://x.test/projects/OXI/pages/guide-k7m2qx9a?view=history#install');
    expect(dom.history.pushState).not.toHaveBeenCalled();
    expect(dom.scrollTo).not.toHaveBeenCalled();
    expect(seen.map((l) => l.corrected)).toEqual([false, true]);
  });

  it('does not ask the leave guard: nobody leaves', () => {
    const guard = vi.fn(() => false);
    const { dom, router } = start('/p/k7m2qx9a?view=edit', guard);
    router.correct('/projects/OXI/pages/guide-k7m2qx9a');
    expect(guard).not.toHaveBeenCalled();
    expect(dom.location.pathname).toBe('/projects/OXI/pages/guide-k7m2qx9a');
  });

  it('does nothing when the address is right', () => {
    const { dom, router, seen } = start('/projects/OXI/pages/guide-k7m2qx9a');
    dom.history.replaceState.mockClear();
    router.correct('/projects/OXI/pages/guide-k7m2qx9a');
    expect(dom.history.replaceState).not.toHaveBeenCalled();
    expect(seen).toHaveLength(1);
  });
});

describe('history and places', () => {
  /** A window with a history that remembers states, as browsers do. */
  function browser(path) {
    const on = {};
    const entries = [{ state: null, url: new URL(path, 'https://x.test') }];
    let at = 0;
    const win = {
      scrollY: 0,
      innerHeight: 500,
      document: { documentElement: { scrollHeight: 9000 } },
      get location() { return entries[at].url; },
      history: {
        get state() { return entries[at].state; },
        pushState: (state, _, href) => (entries.splice(++at, Infinity, { state, url: new URL(href, 'https://x.test') })),
        replaceState: (state, _, href) => (entries[at] = { state, url: new URL(href, 'https://x.test') }),
        back: () => go(-1),
      },
      addEventListener: (t, f) => (on[t] ??= new Set()).add(f),
      removeEventListener: (t, f) => on[t]?.delete(f),
      requestAnimationFrame: () => 0,
      cancelAnimationFrame() {},
      scrollTo: (a, b) => ((win.scrollY = b ?? a.top), [...(on.scroll ?? [])].forEach((f) => f())),
    };
    const go = (by) => ((at += by), [...on.popstate].forEach((f) => f({})));
    return { win, go, entries };
  }
  function start(path, guard) {
    const b = browser(path);
    const seen = [];
    const router = createRouter([{ path: '*', name: 'any' }], { win: b.win, onChange: (loc) => seen.push(loc), guard });
    router.start();
    return { ...b, router, last: () => seen.at(-1) };
  }
  it('returns to where you were on each entry, also with the same address', () => {
    const { win, go, router } = start('/a');
    win.scrollTo(0, 700);
    router.navigate('/a#x');
    win.scrollTo(0, 1500);
    router.navigate('/b');
    expect(win.scrollY).toBe(0);
    go(-1);
    expect(win.scrollY).toBe(1500);
    go(-1);
    expect(win.scrollY).toBe(700);
    go(1);
    expect(win.scrollY).toBe(1500);
  });
  it('says each time that someone goes to a place, also to the same address, but not when it is corrected', () => {
    const { router, last } = start('/a#x');
    expect(last().arrival).toEqual({ hash: '#x', returning: false });
    router.navigate('/a#y');
    const first = last().arrival;
    expect(first).toEqual({ hash: '#y', returning: false });
    router.navigate('/a#y');
    expect(last().arrival).toEqual(first);
    expect(last().arrival).not.toBe(first);
    router.correct('/better');
    expect(last()).toMatchObject({ corrected: true, path: '/better' });
    expect(last()).not.toHaveProperty('arrival');
  });
  it('says when Back returns to where one was, unlike an address typed by hand', () => {
    const { win, go, router, last, entries } = start('/a#x');
    win.scrollTo(0, 700);
    router.navigate('/b');
    go(-1);
    expect(last().arrival).toEqual({ hash: '#x', returning: true });
    entries.push({ state: null, url: new URL('https://x.test/a#typed') });
    go(entries.length - 1);
    expect(last().arrival).toEqual({ hash: '#typed', returning: false });
  });
  it('knows the place even when the browser has not said yet that it scrolled', () => {
    const { win, go, router } = start('/a');
    win.scrollY = 700; // the event comes with the next frame
    router.navigate('/b');
    go(-1);
    expect(win.scrollY).toBe(700);
  });
  it('a replaced address is the same entry: it knows where one came from', () => {
    const { win, router } = start('/list');
    router.navigate('/page');
    router.navigate('/page?tab=2', { replace: true });
    router.navigate('/other', { replace: true, backIf: (from) => from === '/list' });
    expect(win.location.pathname).toBe('/list');
  });
  it('corrects the view along with the path, without a new entry', () => {
    const { win, router } = start('/list');
    router.navigate('/new?view=new');
    const before = win.history.state;
    router.correct('/page?view=edit');
    expect(win.location.pathname + win.location.search).toBe('/page?view=edit');
    expect(win.history.state).toBe(before);
    router.correct('/better');
    expect(win.location.search).toBe('?view=edit');
  });
  it('keeps the place when the address is corrected', () => {
    const { win, go, router } = start('/a');
    router.correct('/better');
    win.scrollTo(0, 700);
    router.navigate('/b');
    go(-1);
    expect([win.location.pathname, win.scrollY]).toEqual(['/better', 700]);
  });
  it('goes back instead of showing the same address twice, if that is where one came from', () => {
    const { win, router, entries } = start('/list');
    const done = () => router.navigate('/page', { replace: true, force: true, backIf: (from) => from === '/page' });
    router.navigate('/page');
    win.scrollTo(0, 700);
    router.navigate('/page?edit');
    done();
    expect([win.location.pathname + win.location.search, win.scrollY]).toEqual(['/page', 700]);
    win.history.back();
    router.navigate('/page?edit');
    done();
    expect(entries.map((e) => e.url.pathname + e.url.search)).toEqual(['/list', '/page']);
  });
  it('remembers the entry before it when a step back was refused', () => {
    const { win, go, router } = start('/page', (href) => href.startsWith('/page'));
    router.navigate('/page?edit', { force: true });
    go(-1);
    let leaving = false;
    const guarded = start('/list', () => leaving);
    guarded.router.navigate('/page?edit', { force: true });
    guarded.go(-1);
    expect(guarded.win.location.search).toBe('?edit');
    leaving = true;
    guarded.router.navigate('/list', { replace: true, backIf: (from) => from === '/list' });
    expect(guarded.win.location.pathname).toBe('/list');
    expect(guarded.entries).toHaveLength(2);
    expect(win.location.pathname).toBe('/page');
  });
});
