// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
import { TITLES_KEY, cachedTitle, forgetTitles, rememberTitle } from './tabTitle.js';

function memoryStorage(initial = {}) {
  const data = { ...initial };
  return { getItem: (k) => data[k] ?? null, setItem: (k, v) => (data[k] = String(v)), removeItem: (k) => delete data[k], data };
}
const blocked = { getItem() { throw new Error('denied'); }, setItem() { throw new Error('denied'); }, removeItem() { throw new Error('denied'); } };

describe('tab title cache', () => {
  it('remembers the final title per path', () => {
    const s = memoryStorage();
    rememberTitle('/issues/WR-1', 'WR-1 Fix login – Website Relaunch – Projects – Acme Tracker', s);
    expect(cachedTitle('/issues/WR-1', s)).toBe('WR-1 Fix login – Website Relaunch – Projects – Acme Tracker');
    expect(cachedTitle('/issues/WR-2', s)).toBeNull();
  });
  it('keeps only the most recent paths', () => {
    const s = memoryStorage();
    for (let i = 0; i < 60; i++) rememberTitle(`/issues/WR-${i}`, `WR-${i}`, s);
    expect(cachedTitle('/issues/WR-59', s)).toBe('WR-59');
    expect(cachedTitle('/issues/WR-0', s)).toBeNull();
    expect(Object.keys(JSON.parse(s.data[TITLES_KEY]))).toHaveLength(40);
  });
  it('is forgotten on sign-out', () => {
    const s = memoryStorage();
    rememberTitle('/projects/WR', 'Website Relaunch – Projects – Acme Tracker', s);
    forgetTitles(s);
    expect(cachedTitle('/projects/WR', s)).toBeNull();
  });
  it('survives blocked or corrupt storage', () => {
    expect(() => rememberTitle('/x', 'X', blocked)).not.toThrow();
    expect(cachedTitle('/x', blocked)).toBeNull();
    expect(cachedTitle('/x', memoryStorage({ [TITLES_KEY]: '{nope' }))).toBeNull();
  });
});

// The pre-paint boot script can't import modules; it reads the same cache.
describe('public/theme-boot.js tab title', () => {
  const src = readFileSync(new URL('../../public/theme-boot.js', import.meta.url), 'utf8');
  const doc = () => ({ documentElement: { dataset: {}, style: {} }, title: 'OxiDocket' });
  const run = (d, local, session, path) => runInNewContext(src, { document: d, localStorage: local, sessionStorage: session, location: { pathname: path }, matchMedia: () => ({ matches: false }) });

  it('shows this page\'s last final title on reload, before the app loads', () => {
    const session = memoryStorage();
    rememberTitle('/issues/WR-1', 'WR-1 Fix login – Website Relaunch – Projects – Acme Tracker', session);
    const d = doc();
    run(d, memoryStorage({ 'oxidocket.instanceName': 'Acme Tracker' }), session, '/issues/WR-1');
    expect(d.title).toBe('WR-1 Fix login – Website Relaunch – Projects – Acme Tracker');
  });
  it('otherwise the cached instance name', () => {
    const d = doc();
    run(d, memoryStorage({ 'oxidocket.instanceName': 'Acme Tracker' }), memoryStorage(), '/issues/WR-9');
    expect(d.title).toBe('Acme Tracker');
  });
  it('keeps the default when storage is blocked', () => {
    const d = doc();
    run(d, blocked, blocked, '/');
    expect(d.title).toBe('OxiDocket');
  });
});
