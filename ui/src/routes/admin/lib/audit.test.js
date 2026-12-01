import { describe, expect, it } from 'vitest';
import { actionOptions, actorName, AUDIT_FILTERS, exportHref } from './audit.js';
import { dayEndExclusive, dayStart, parseFilters } from './filters.js';

describe('actionOptions', () => {
  it('offers each family as a prefix, then its actions', () => {
    const opts = actionOptions([
      { value: 'user.update', count: 3 },
      { value: 'auth.login', count: 10 },
      { value: 'auth.login_failed', count: 2 },
    ]);
    expect(opts.map((o) => o.value)).toEqual(['', 'auth.', 'auth.login', 'auth.login_failed', 'user.', 'user.update']);
    expect(opts[1].label).toBe('auth.* (12)');
  });
  it('keeps a value from the URL that the facets do not list', () => {
    expect(actionOptions([], 'project.').at(-1)).toEqual({ value: 'project.', label: 'project.' });
  });
});

describe('exportHref', () => {
  it('exports with the same filters as the list', () => {
    const f = parseFilters({ actor: 'ada', action: 'user.', from: '2026-11-01', to: '2026-11-30' }, AUDIT_FILTERS);
    const url = new URL(exportHref(f, 'csv'), 'http://x');
    expect(url.pathname).toBe('/api/v1/admin/audit/export');
    expect(Object.fromEntries(url.searchParams)).toEqual({
      actor: 'ada',
      action: 'user.',
      from: dayStart('2026-11-01'),
      to: dayEndExclusive('2026-11-30'),
      format: 'csv',
    });
  });
});

describe('actorName', () => {
  it('names users, deleted users and anonymous events', () => {
    expect(actorName({ actor: { username: 'ada', display_name: 'Ada' } })).toBe('Ada');
    expect(actorName({ actor: null, actor_id: 'x' })).toBe('A deleted user');
    expect(actorName({ actor: null, actor_id: null })).toBe('Someone signed out');
  });
});
