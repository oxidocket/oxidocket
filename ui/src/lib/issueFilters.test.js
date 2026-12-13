// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import {
  activeCount,
  apiQuery,
  compareIssues,
  emptyFilters,
  filtersToQuery,
  matchesFilters,
  parseFilters,
  parseIssueKey,
  toSearch,
  toggleValue,
} from './issueFilters.js';

describe('filters <-> URL', () => {
  it('parses comma lists, trimming and de-duplicating', () => {
    const f = parseFilters({ status: 's1, s2,,s1', assignee: 'me,unassigned', label: 'ui', q: '  crash ', order: 'updated' });
    expect(f.status).toEqual(['s1', 's2']);
    expect(f.assignee).toEqual(['me', 'unassigned']);
    expect(f.label).toEqual(['ui']);
    expect(f.q).toBe('crash');
    expect(f.order).toBe('updated');
  });

  it('falls back to defaults for unknown values', () => {
    const f = parseFilters({ order: 'priority; DROP', category: 'todo,bogus' });
    expect(f.order).toBe('rank');
    expect(f.category).toEqual(['todo']);
    expect(parseFilters()).toEqual(emptyFilters());
  });

  it('round-trips through the query', () => {
    const f = { ...emptyFilters(), status: ['a', 'b'], type: ['t'], label: ['x'], assignee: ['me'], q: 'hi there', order: 'created' };
    expect(parseFilters(filtersToQuery(f))).toEqual(f);
  });

  it('keeps a clean URL for the default view and preserves unrelated keys', () => {
    expect(filtersToQuery(emptyFilters())).toEqual({});
    expect(filtersToQuery({ ...emptyFilters(), q: '  ' }, { issue: 'OXI-1', status: 'old' })).toEqual({ issue: 'OXI-1' });
  });

  it('serialises a query in a stable order', () => {
    expect(toSearch({ q: 'a b', category: 'todo', issue: 'OXI-1' })).toBe('?category=todo&issue=OXI-1&q=a+b');
    expect(toSearch({})).toBe('');
  });

  it('builds the API query with order and paging', () => {
    const f = { ...emptyFilters(), category: ['todo', 'done'], q: 'x&y' };
    const q = new URLSearchParams(apiQuery(f, { limit: 50, cursor: 'abc' }));
    expect(q.get('category')).toBe('todo,done');
    expect(q.get('q')).toBe('x&y');
    expect(q.get('order')).toBe('rank');
    expect(q.get('limit')).toBe('50');
    expect(q.get('cursor')).toBe('abc');
    expect(q.has('status')).toBe(false);
  });

  it('counts active filters and toggles values', () => {
    let f = emptyFilters();
    expect(activeCount(f)).toBe(0);
    f = toggleValue(f, 'label', 'ui');
    f = toggleValue(f, 'label', 'api');
    expect(f.label).toEqual(['ui', 'api']);
    f = toggleValue(f, 'label', 'ui');
    expect(f.label).toEqual(['api']);
    expect(activeCount({ ...f, q: 'x', order: 'created' })).toBe(2);
  });
});

describe('matchesFilters', () => {
  const issue = {
    id: 'i1', key: 'OXI-7', number: 7, summary: 'Login crash on Safari',
    status: { id: 's1', category: 'in_progress' }, type: { id: 't1' }, labels: ['ui', 'auth'],
    assignee: { id: 'u1' },
  };
  const f = (o) => ({ ...emptyFilters(), ...o });

  it('matches every dimension', () => {
    expect(matchesFilters(issue, f({}))).toBe(true);
    expect(matchesFilters(issue, f({ status: ['s2'] }))).toBe(false);
    expect(matchesFilters(issue, f({ category: ['in_progress'] }))).toBe(true);
    expect(matchesFilters(issue, f({ type: ['t2'] }))).toBe(false);
    expect(matchesFilters(issue, f({ label: ['auth', 'x'] }))).toBe(true);
    expect(matchesFilters(issue, f({ label: ['x'] }))).toBe(false);
  });

  it('understands me and unassigned', () => {
    expect(matchesFilters(issue, f({ assignee: ['me'] }), { me: 'u1' })).toBe(true);
    expect(matchesFilters(issue, f({ assignee: ['me'] }), { me: 'u2' })).toBe(false);
    expect(matchesFilters(issue, f({ assignee: ['unassigned'] }))).toBe(false);
    expect(matchesFilters({ ...issue, assignee: null }, f({ assignee: ['unassigned', 'u9'] }))).toBe(true);
    expect(matchesFilters({ ...issue, assignee: null }, f({ assignee: ['me'] }), { me: undefined })).toBe(false);
  });

  it('matches text on summary, key or number, and keeps issues already shown', () => {
    expect(matchesFilters(issue, f({ q: 'safari' }))).toBe(true);
    expect(matchesFilters(issue, f({ q: 'oxi-7' }))).toBe(true);
    expect(matchesFilters(issue, f({ q: '7' }))).toBe(true);
    expect(matchesFilters(issue, f({ q: 'in the description' }))).toBe(false);
    expect(matchesFilters(issue, f({ q: 'in the description' }), { present: true })).toBe(true);
  });
});

describe('compareIssues', () => {
  const a = { id: 'a', rank: '0001', created_at: '2026-01-01T00:00:00Z', updated_at: '2026-03-01T00:00:00Z' };
  const b = { id: 'b', rank: '0002', created_at: '2026-02-01T00:00:00Z', updated_at: '2026-02-01T00:00:00Z' };
  it('orders by rank ascending, otherwise newest first', () => {
    expect([b, a].sort(compareIssues('rank')).map((i) => i.id)).toEqual(['a', 'b']);
    expect([a, b].sort(compareIssues('created')).map((i) => i.id)).toEqual(['b', 'a']);
    expect([b, a].sort(compareIssues('updated')).map((i) => i.id)).toEqual(['a', 'b']);
  });
});

describe('parseIssueKey', () => {
  it('recognises keys loosely typed into the palette', () => {
    expect(parseIssueKey('oxi-42')).toBe('OXI-42');
    expect(parseIssueKey('  AB2-007 ')).toBe('AB2-7');
  });
  it('rejects everything else', () => {
    for (const s of ['OXI', 'OXI-', 'OXI-0', '1OX-2', 'O-1', 'OXI-1 extra', 'go to OXI-1', '', null]) expect(parseIssueKey(s)).toBeNull();
  });
});
