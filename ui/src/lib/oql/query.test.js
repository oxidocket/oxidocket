// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { draftFor, parseSearchState, searchHref, searchQuery } from './url.js';
import { ME, NOBODY, emptyBasic, fromOql, toOql } from './builder.js';
import { searchTopics } from './topics.js';
import { countText } from './total.js';

describe('how many issues', () => {
  it('says the real total, or a floor when there are too many to count', () => {
    expect(countText({ count: 1234, exact: true }, 50, true)).toBe('1,234 issues');
    expect(countText({ count: 1, exact: true }, 1, false)).toBe('1 issue');
    expect(countText({ count: 10000, exact: false }, 50, true)).toBe('10,000+ issues');
    expect(countText({ count: 0, exact: true }, 0, false)).toBe('0 issues');
  });
  it('falls back to what is loaded when the server could not count', () => {
    expect(countText(null, 50, true)).toBe('50+ issues');
    expect(countText(undefined, 3, false)).toBe('3 issues');
  });
});

describe('live topics for search', () => {
  it('follows the results’ projects first, then others, within the stream’s budget', () => {
    const items = [{ project_id: 'b' }, { project_id: 'a' }, { project_id: 'b' }];
    const projects = [{ id: 'a' }, { id: 'c' }, { id: 'd', is_archived: true }, { id: 'e' }];
    expect(searchTopics(items, projects)).toEqual(['project:a', 'project:b', 'project:c', 'project:e']);
    expect(searchTopics(items, projects, 3)).toEqual(['project:a', 'project:b', 'project:c']);
    const many = Array.from({ length: 300 }, (_, n) => ({ id: `p${n}` }));
    expect(searchTopics([], many)).toHaveLength(40);
  });
});

describe('the editor’s text for a URL', () => {
  const f = { id: 'f1', oql: 'label = ui' };
  const at = (query) => parseSearchState(query);
  it('shows the query run, else the saved filter’s, else nothing', () => {
    expect(draftFor(at({ oql: 'status = Done' }), null)).toBe('status = Done');
    expect(draftFor(at({ filter: 'f1', oql: 'label = ux' }), f)).toBe('label = ux');
    expect(draftFor(at({ filter: 'f1' }), f)).toBe('label = ui');
    expect(draftFor(at({}), f)).toBe('');
  });
  it('waits for the right filter to load', () => {
    expect(draftFor(at({ filter: 'f1' }), null)).toBe(null);
    expect(draftFor(at({ filter: 'f2' }), f)).toBe(null);
  });
  it('follows Back and Forward between a filter, an edit of it and a blank search', () => {
    // ?filter=f1 → ?filter=f1&oql=edited → back → sidebar "Search"
    const steps = [{ filter: 'f1' }, { filter: 'f1', oql: 'label = ux' }, { filter: 'f1' }, {}];
    expect(steps.map((q) => draftFor(at(q), f))).toEqual(['label = ui', 'label = ux', 'label = ui', '']);
  });
});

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
        assignee: [ME, 'bob'],
        label: ['ui'],
        text: 'login "fails"',
        order: { field: 'updated', dir: 'DESC' },
      }),
    ).toBe('project = OXI AND status IN ("In Progress", Done) AND assignee IN (me(), bob) AND label = ui AND text ~ "login \\"fails\\"" ORDER BY updated DESC');
    expect(toOql({ ...emptyBasic(), assignee: [NOBODY] })).toBe('assignee IS EMPTY');
    expect(toOql({ ...emptyBasic(), assignee: ['bob', NOBODY] })).toBe('(assignee = bob OR assignee IS EMPTY)');
  });

  it('keeps values that look like its own markers as plain values', () => {
    // A user literally named `me()`, a label `EMPTY`: quoted, never the function or "nobody".
    expect(fromOql('assignee = "me()" AND label = "EMPTY"')).toEqual({ ...emptyBasic(), assignee: ['me()'], label: ['EMPTY'] });
    expect(toOql({ ...emptyBasic(), assignee: ['me()'], label: ['EMPTY'] })).toBe('assignee = "me()" AND label = "EMPTY"');
    expect(fromOql('assignee IN (me(), "me()")')).toEqual({ ...emptyBasic(), assignee: [ME, 'me()'] });
    for (const m of [{ ...emptyBasic(), assignee: [ME, 'me()', NOBODY] }, { ...emptyBasic(), label: ['EMPTY'] }]) expect(fromOql(toOql(m))).toEqual(m);
  });

  it('reads back the OQL it writes', () => {
    const models = [
      { ...emptyBasic(), project: ['OXI', 'WEB'], type: ['Bug'], priority: ['high', 'highest'], order: { field: 'priority', dir: 'ASC' } },
      { ...emptyBasic(), assignee: ['bob', NOBODY], text: 'a "b"' },
      { ...emptyBasic(), assignee: [NOBODY], status: ['To Do'] },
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
