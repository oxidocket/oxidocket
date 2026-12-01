import { describe, expect, it } from 'vitest';
import { actionOptions, actorName, AUDIT_FILTERS, exportHref, targetLabel } from './audit.js';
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

describe('targetLabel', () => {
  it('names the target, with its kind, and keeps a short id only when the name is gone', () => {
    expect(targetLabel({ target_type: 'board', target_id: 'b1', target_name: 'Roadmap' })).toBe('Board: Roadmap');
    expect(targetLabel({ target_type: 'user', target_id: 'u', target_name: 'jane.doe' })).toBe('jane.doe');
    expect(targetLabel({ target_type: 'project', target_id: 'p', target_name: 'Website Relaunch (WR)' })).toBe('Website Relaunch (WR)');
    expect(targetLabel({ target_type: 'board', target_id: '01a23281-aaaa-bbbb', target_name: null })).toBe('Deleted board 01a23281');
    // Unnamed kinds are not "deleted" just because they have no name.
    expect(targetLabel({ target_type: 'export', target_id: '01a2329c-aaaa-bbbb', target_name: null })).toBe('Export 01a2329c');
    expect(targetLabel({ target_type: 'session', target_id: '5395e370-aaaa-bbbb', target_name: null })).toBe('Session 5395e370');
    expect(targetLabel({ target_type: 'instance', target_id: 'settings' })).toBe('Instance settings');
    expect(targetLabel({ target_type: 'saved_filter', target_id: 'x', target_name: 'Mine' })).toBe('Filter: Mine');
  });
});

describe('actorName', () => {
  it('names users, deleted users and anonymous events', () => {
    expect(actorName({ actor: { username: 'ada', display_name: 'Ada' } })).toBe('Ada');
    expect(actorName({ actor: null, actor_id: 'x' })).toBe('A deleted user');
    expect(actorName({ actor: null, actor_id: null })).toBe('Someone signed out');
  });
});
