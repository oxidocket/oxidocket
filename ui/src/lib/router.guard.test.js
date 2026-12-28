// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it, vi } from 'vitest';
import { createRouter } from './router.js';

function fakeWindow(path = '/admin/settings') {
  const listeners = {};
  const win = {
    location: new URL(`http://app.test${path}`),
    history: {
      pushState: vi.fn((_, __, href) => (win.location = new URL(href, win.location.href))),
      replaceState: vi.fn((_, __, href) => (win.location = new URL(href, win.location.href))),
    },
    addEventListener: (t, fn) => (listeners[t] = fn),
    removeEventListener: () => {},
    scrollTo: () => {},
  };
  return { win, listeners };
}
const routes = [{ path: '*', name: 'any' }];

describe('router leave guard', () => {
  it('lets the guard veto navigation, and force skip it', () => {
    const { win } = fakeWindow();
    const guard = vi.fn(() => false);
    const r = createRouter(routes, { win, onChange: () => {}, guard });
    r.start();
    r.navigate('/projects');
    expect(guard).toHaveBeenCalledWith('/projects');
    expect(win.location.pathname).toBe('/admin/settings');
    r.navigate('/projects', { force: true });
    expect(win.location.pathname).toBe('/projects');
  });

  it('guards link clicks', () => {
    const { win, listeners } = fakeWindow();
    const r = createRouter(routes, { win, onChange: () => {}, guard: () => false });
    r.start();
    const a = { href: 'http://app.test/home', origin: 'http://app.test', pathname: '/home', target: '', hasAttribute: () => false };
    const event = { button: 0, target: { closest: () => a }, preventDefault: vi.fn(), defaultPrevented: false };
    listeners.click(event);
    expect(event.preventDefault).toHaveBeenCalled();
    expect(win.location.pathname).toBe('/admin/settings');
  });

  it('undoes a back/forward step the guard refuses', () => {
    const { win, listeners } = fakeWindow();
    const onChange = vi.fn();
    const r = createRouter(routes, { win, onChange, guard: (href) => href.startsWith('/admin/settings') });
    r.start();
    onChange.mockClear();
    win.location = new URL('http://app.test/projects');
    listeners.popstate();
    expect(win.history.pushState).toHaveBeenCalledWith(expect.anything(), '', '/admin/settings');
    expect(onChange).not.toHaveBeenCalled();
  });

  it('allows everything without a guard', () => {
    const { win } = fakeWindow();
    const r = createRouter(routes, { win, onChange: () => {} });
    r.start();
    r.navigate('/x');
    expect(win.location.pathname).toBe('/x');
  });
});
