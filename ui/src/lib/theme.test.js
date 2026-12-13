// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it, vi } from 'vitest';
import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
import { STORAGE_KEY, THEMES, applyTheme, nextTheme, normalize, readCached, resolveTheme, watchSystem } from './theme.js';

function memoryStorage(initial = {}) {
  const data = { ...initial };
  return { getItem: (k) => data[k] ?? null, setItem: (k, v) => (data[k] = String(v)), data };
}
function throwingStorage() {
  const boom = () => {
    throw new Error('denied');
  };
  return { getItem: boom, setItem: boom };
}
function fakeDoc() {
  return { documentElement: { dataset: {}, style: {} } };
}
const media = (light) => () => ({ matches: light, addEventListener: vi.fn(), removeEventListener: vi.fn() });

describe('normalize', () => {
  it('accepts the three themes and defaults to dark', () => {
    for (const t of THEMES) expect(normalize(t)).toBe(t);
    expect(normalize('neon')).toBe('dark');
    expect(normalize(undefined)).toBe('dark');
  });
});

describe('resolveTheme', () => {
  it('maps preferences to a concrete theme', () => {
    expect(resolveTheme('dark', true)).toBe('dark');
    expect(resolveTheme('light', false)).toBe('light');
    expect(resolveTheme('system', true)).toBe('light');
    expect(resolveTheme('system', false)).toBe('dark');
    expect(resolveTheme('bogus', true)).toBe('dark');
  });
});

describe('nextTheme', () => {
  it('cycles dark -> light -> system -> dark', () => {
    expect(nextTheme('dark')).toBe('light');
    expect(nextTheme('light')).toBe('system');
    expect(nextTheme('system')).toBe('dark');
  });
});

describe('readCached', () => {
  it('reads a valid cached preference', () => {
    expect(readCached(memoryStorage({ [STORAGE_KEY]: 'light' }))).toBe('light');
  });
  it('falls back to dark for missing, invalid or blocked storage', () => {
    expect(readCached(memoryStorage())).toBe('dark');
    expect(readCached(memoryStorage({ [STORAGE_KEY]: 'x' }))).toBe('dark');
    expect(readCached(throwingStorage())).toBe('dark');
    expect(readCached(undefined)).toBe('dark');
  });
});

describe('applyTheme', () => {
  it('sets the data-theme attribute, color-scheme and caches the preference', () => {
    const doc = fakeDoc();
    const storage = memoryStorage();
    const resolved = applyTheme('system', { doc, storage, matchMedia: media(true) });
    expect(resolved).toBe('light');
    expect(doc.documentElement.dataset.theme).toBe('light');
    expect(doc.documentElement.dataset.themePref).toBe('system');
    expect(doc.documentElement.style.colorScheme).toBe('light');
    expect(storage.data[STORAGE_KEY]).toBe('system');
  });
  it('survives storage that throws', () => {
    const doc = fakeDoc();
    expect(applyTheme('light', { doc, storage: throwingStorage(), matchMedia: media(false) })).toBe('light');
  });
});

describe('watchSystem', () => {
  it('subscribes to prefers-color-scheme and unsubscribes', () => {
    const mq = { matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() };
    const cb = vi.fn();
    const stop = watchSystem(cb, () => mq);
    const handler = mq.addEventListener.mock.calls[0][1];
    handler({ matches: true });
    expect(cb).toHaveBeenCalledWith('light');
    stop();
    expect(mq.removeEventListener).toHaveBeenCalledWith('change', handler);
  });
});

// The pre-paint boot script cannot import modules (that would defer it and
// flash the wrong theme), so it re-implements resolution. Keep them in sync.
describe('public/theme-boot.js', () => {
  const src = readFileSync(new URL('../../public/theme-boot.js', import.meta.url), 'utf8');
  const cases = [];
  for (const cached of [...THEMES, null, 'junk']) for (const light of [true, false]) cases.push([cached, light]);
  it.each(cases)('agrees with resolveTheme for cached=%s, systemLight=%s', (cached, light) => {
    const doc = fakeDoc();
    const storage = memoryStorage(cached ? { [STORAGE_KEY]: cached } : {});
    runInNewContext(src, { document: doc, localStorage: storage, matchMedia: media(light) });
    expect(doc.documentElement.dataset.theme).toBe(resolveTheme(readCached(storage), light));
    expect(doc.documentElement.style.colorScheme).toBe(doc.documentElement.dataset.theme);
  });
  it('titles the tab with the cached instance name before the app loads', () => {
    const doc = { ...fakeDoc(), title: 'OxiDocket' };
    runInNewContext(src, { document: doc, localStorage: memoryStorage({ 'oxidocket.instanceName': 'Acme Tracker' }), matchMedia: media(false) });
    expect(doc.title).toBe('Acme Tracker');
    const fresh = { ...fakeDoc(), title: 'OxiDocket' };
    runInNewContext(src, { document: fresh, localStorage: memoryStorage(), matchMedia: media(false) });
    expect(fresh.title).toBe('OxiDocket');
  });
  it('defaults to dark when storage is blocked', () => {
    const doc = fakeDoc();
    runInNewContext(src, { document: doc, get localStorage() { throw new Error('blocked'); }, matchMedia: media(true) });
    expect(doc.documentElement.dataset.theme).toBe('dark');
  });
});
