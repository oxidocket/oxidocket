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
    expect(win.history.pushState).toHaveBeenCalledWith(null, '', '/projects');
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
    router.correct('/projects/OXI/pages/guide-k7m2qx9a');
    expect(dom.history.replaceState).not.toHaveBeenCalled();
    expect(seen).toHaveLength(1);
  });
});
