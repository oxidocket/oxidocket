import { describe, expect, it } from 'vitest';
import { parseSearchState, searchHref, searchQuery } from './url.js';
import { emptyBasic, fromOql, toOql } from './builder.js';

describe('URL ↔ search state', () => {
  it('reads the query, the saved filter, the open issue and the mode', () => {
    expect(parseSearchState({ oql: 'status = Done', filter: 'f1', issue: 'oxi-4', mode: 'basic' })).toEqual({ oql: 'status = Done', filter: 'f1', issue: 'OXI-4', mode: 'basic' });
    expect(parseSearchState({})).toEqual({ oql: '', filter: null, issue: null, mode: 'advanced' });
    expect(parseSearchState({ mode: 'weird' }).mode).toBe('advanced');
  });

  it('writes a clean, stable URL and round-trips any text', () => {
    expect(searchHref({ oql: '', filter: null, issue: null, mode: 'advanced' })).toBe('/search');
    const state = { oql: 'summary ~ "a&b=c #1 🐛" ORDER BY key', filter: null, issue: 'OXI-2', mode: 'basic' };
    const href = searchHref(state);
    expect(href.startsWith('/search?')).toBe(true);
    const params = Object.fromEntries(new URL(href, 'http://x').searchParams);
    expect(parseSearchState(params)).toEqual(state);
  });

  it('keeps unrelated keys of a base query and drops cleared ones', () => {
    expect(searchQuery({ oql: 'x', issue: null }, { issue: 'OXI-1', other: '1' })).toEqual({ oql: 'x', other: '1' });
    expect(searchQuery({ issue: 'OXI-9' }, { oql: 'x', mode: 'basic' })).toEqual({ oql: 'x', mode: 'basic', issue: 'OXI-9' });
  });
});

describe('basic builder', () => {
  it('writes OQL for the chosen values, quoting where needed', () => {
    expect(toOql(emptyBasic())).toBe('');
    expect(
      toOql({
        ...emptyBasic(),
        project: ['OXI'],
        status: ['In Progress', 'Done'],
        assignee: ['me()', 'bob'],
        label: ['ui'],
        text: 'login "fails"',
        order: { field: 'updated', dir: 'DESC' },
      }),
    ).toBe('project = OXI AND status IN ("In Progress", Done) AND assignee IN (me(), bob) AND label = ui AND text ~ "login \\"fails\\"" ORDER BY updated DESC');
    expect(toOql({ ...emptyBasic(), assignee: ['EMPTY'] })).toBe('assignee IS EMPTY');
    expect(toOql({ ...emptyBasic(), assignee: ['bob', 'EMPTY'] })).toBe('(assignee = bob OR assignee IS EMPTY)');
  });

  it('reads back the OQL it writes', () => {
    const models = [
      { ...emptyBasic(), project: ['OXI', 'WEB'], type: ['Bug'], priority: ['high', 'highest'], order: { field: 'priority', dir: 'ASC' } },
      { ...emptyBasic(), assignee: ['bob', 'EMPTY'], text: 'a "b"' },
      { ...emptyBasic(), assignee: ['EMPTY'], status: ['To Do'] },
    ];
    for (const m of models) expect(fromOql(toOql(m))).toEqual(m);
  });

  it('accepts hand-written OQL it can show, in any case and spacing', () => {
    expect(fromOql('Status=Done and PROJECT in (oxi)  order by Created')).toEqual({ ...emptyBasic(), status: ['Done'], project: ['oxi'], order: { field: 'created', dir: 'ASC' } });
    expect(fromOql("label = 'ui'")).toEqual({ ...emptyBasic(), label: ['ui'] });
  });

  it('refuses OQL it cannot show faithfully', () => {
    for (const oql of [
      'status = Done OR label = ui',
      'NOT status = Done',
      'created > -7d',
      'status != Done',
      'summary ~ x',
      'status = Done AND status = Open',
      'labels = ui',
      'status = "open',
      'assignee IN (bob',
      'ORDER BY priority DESC, key',
    ]) {
      expect(fromOql(oql), oql).toBe(null);
    }
  });
});
