// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { apiParams, dayEndExclusive, dayStart, filtersHref, filtersToQuery, isFiltered, parseFilters } from './filters.js';

const USERS = {
  q: { type: 'text' },
  status: { type: 'enum', values: ['all', 'active', 'inactive'], default: 'all' },
  role: { type: 'enum', values: ['all', 'admin', 'member'], default: 'all' },
};
const AUDIT = {
  actor: { type: 'text' },
  action: { type: 'text' },
  from: { type: 'date' },
  to: { type: 'date' },
};

describe('parseFilters', () => {
  it('fills defaults for missing keys', () => {
    expect(parseFilters({}, USERS)).toEqual({ q: '', status: 'all', role: 'all' });
  });
  it('reads values from the URL query, trimming text', () => {
    expect(parseFilters({ q: '  ada ', status: 'inactive', role: 'admin' }, USERS)).toEqual({ q: 'ada', status: 'inactive', role: 'admin' });
  });
  it('drops unknown enum values and malformed dates instead of trusting the URL', () => {
    expect(parseFilters({ status: 'banana' }, USERS).status).toBe('all');
    expect(parseFilters({ from: '2026-13-45', to: 'yesterday' }, AUDIT)).toMatchObject({ from: '', to: '' });
    expect(parseFilters({ from: '2026-11-02' }, AUDIT).from).toBe('2026-11-02');
  });
  it('ignores keys outside the schema', () => {
    expect(parseFilters({ user: 'x', q: 'a' }, USERS)).toEqual({ q: 'a', status: 'all', role: 'all' });
  });
});

describe('filtersToQuery / filtersHref', () => {
  it('omits defaults and empty values so URLs stay short', () => {
    expect(filtersToQuery({ q: '', status: 'all', role: 'admin' }, USERS)).toEqual({ role: 'admin' });
  });
  it('round-trips through the URL', () => {
    const f = { q: 'grace hopper', status: 'active', role: 'all' };
    const href = filtersHref('/admin/users', f, USERS);
    expect(href).toBe('/admin/users?q=grace+hopper&status=active');
    const query = Object.fromEntries(new URL(href, 'http://x').searchParams);
    expect(parseFilters(query, USERS)).toEqual(f);
  });
  it('keeps extra (non-filter) parameters such as an open drawer', () => {
    expect(filtersHref('/admin/users', { q: 'a', status: 'all', role: 'all' }, USERS, { user: 'u1' })).toBe('/admin/users?q=a&user=u1');
    expect(filtersHref('/admin/users', { q: '', status: 'all', role: 'all' }, USERS)).toBe('/admin/users');
  });
  it('knows when anything is filtered', () => {
    expect(isFiltered({ q: '', status: 'all', role: 'all' }, USERS)).toBe(false);
    expect(isFiltered({ q: '', status: 'all', role: 'admin' }, USERS)).toBe(true);
  });
});

describe('dates for the API', () => {
  it('starts a day at local midnight and ends it exclusively at the next midnight', () => {
    expect(new Date(dayStart('2026-03-07')).getTime()).toBe(new Date(2026, 2, 7).getTime());
    expect(new Date(dayEndExclusive('2026-03-07')).getTime()).toBe(new Date(2026, 2, 8).getTime());
    expect(new Date(dayEndExclusive('2026-12-31')).getTime()).toBe(new Date(2027, 0, 1).getTime());
    expect(dayStart('')).toBeNull();
  });
  it('maps filters to API parameters, dropping empties', () => {
    const p = apiParams({ actor: 'ada', action: '', from: '2026-03-07', to: '2026-03-07' }, AUDIT);
    expect(p.get('actor')).toBe('ada');
    expect(p.has('action')).toBe(false);
    expect(p.get('from')).toBe(dayStart('2026-03-07'));
    expect(p.get('to')).toBe(dayEndExclusive('2026-03-07'));
  });
  it('lets a schema rename or translate a value for the API', () => {
    const schema = { status: { type: 'enum', values: ['all', 'active', 'inactive'], default: 'all', api: (v) => ['is_active', v === 'active'] } };
    expect(apiParams({ status: 'inactive' }, schema).toString()).toBe('is_active=false');
    expect(apiParams({ status: 'all' }, schema).toString()).toBe('');
  });
});
