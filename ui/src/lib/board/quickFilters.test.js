// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { activeQuickFilters, matchesQuick, parseQuick, quickToQuery } from './quickFilters.js';

const card = (extra = {}) => ({ id: 'i', key: 'OXI-12', summary: 'Fix login redirect', type_id: 't1', status_id: 's', priority: 'medium', assignee_id: null, estimate: 1, parent_id: null, labels: ['auth'], rank: 'a', sprint_id: null, ...extra });

describe('quick filters', () => {
  it('reads and writes the URL query, dropping empty values', () => {
    const q = parseQuick({ q: ' login ', who: 'me,u2', type: 't1', prio: 'high,highest', label: 'auth', other: 'x' });
    expect(q).toEqual({ text: 'login', who: ['me', 'u2'], type: ['t1'], prio: ['high', 'highest'], label: ['auth'] });
    expect(quickToQuery(q, { other: 'x', issue: 'OXI-1' })).toEqual({ other: 'x', issue: 'OXI-1', q: 'login', who: 'me,u2', type: 't1', prio: 'high,highest', label: 'auth' });
    expect(quickToQuery(parseQuick({}), { q: 'old', who: 'me' })).toEqual({});
    expect(activeQuickFilters(parseQuick({ who: 'me', q: 'x' }))).toBe(2);
  });

  it('matches cards on text (summary or key), people, type, priority and labels', () => {
    const me = 'u1';
    const m = (query, c) => matchesQuick(parseQuick(query), c, me);
    expect(m({}, card())).toBe(true);
    expect(m({ q: 'LOGIN' }, card())).toBe(true);
    expect(m({ q: 'oxi-12' }, card())).toBe(true);
    expect(m({ q: 'billing' }, card())).toBe(false);
    expect(m({ who: 'me' }, card({ assignee_id: 'u1' }))).toBe(true);
    expect(m({ who: 'me' }, card())).toBe(false);
    expect(m({ who: 'none' }, card())).toBe(true);
    expect(m({ who: 'u2,none' }, card({ assignee_id: 'u2' }))).toBe(true);
    expect(m({ type: 't2' }, card())).toBe(false);
    expect(m({ prio: 'high' }, card())).toBe(false);
    expect(m({ label: 'ui,auth' }, card())).toBe(true);
    expect(m({ label: 'ui' }, card())).toBe(false);
  });
});
