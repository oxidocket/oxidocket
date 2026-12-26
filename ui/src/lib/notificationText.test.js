// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { describeNotification, eventCount, fieldList, groupBySubject, sortReasons, subjectOf, unreadText } from './notificationText.js';

const ada = { display_name: 'Ada', username: 'ada' };

describe('describeNotification', () => {
  it('leads with the most important reason', () => {
    expect(describeNotification({ actor: ada, reasons: ['commented', 'mentioned'], comment_id: 'c', events: 1 })).toEqual({
      who: 'Ada',
      text: 'mentioned you in a comment',
      more: '',
    });
    expect(describeNotification({ actor: ada, reasons: ['assigned'], events: 1 }).text).toBe('assigned it to you');
  });

  it('names changed fields and counts folded events', () => {
    const d = describeNotification({ actor: ada, reasons: ['updated'], fields: ['priority', 'due_date', 'status'], events: 3 });
    expect(d.text).toBe('changed priority, due date and status');
    expect(d.more).toBe('3 updates');
  });

  it('does not repeat a status change already described as resolved', () => {
    expect(describeNotification({ actor: ada, reasons: ['updated', 'resolved'], fields: ['status'], events: 1 })).toEqual({ who: 'Ada', text: 'moved it to done', more: '' });
  });

  it('copes with a deleted actor', () => {
    expect(describeNotification({ actor: null, reasons: ['commented'], events: 1 }).who).toBe('Someone');
  });
});

describe('eventCount', () => {
  it('names what was folded', () => {
    expect(eventCount({ events: 20, comments: 20 })).toBe('20 comments');
    expect(eventCount({ events: 4, comments: 0 })).toBe('4 updates');
    expect(eventCount({ events: 5 })).toBe('5 updates');
    expect(eventCount({ events: 5, comments: 2 })).toBe('5 changes');
  });
});

describe('helpers', () => {
  it('lists fields', () => {
    expect(fieldList([])).toBe('');
    expect(fieldList(['summary'])).toBe('summary');
    expect(fieldList(['summary', 'labels'])).toBe('summary and labels');
  });
  it('sorts reasons', () => expect(sortReasons(['updated', 'assigned', 'mentioned'])).toEqual(['mentioned', 'assigned', 'updated']));
  it('groups by subject in first-seen order', () => {
    const a = { id: 'a', key: 'A-1' };
    const b = { id: 'b', key: 'B-1' };
    const groups = groupBySubject([
      { id: 1, issue: a, read_at: null },
      { id: 2, issue: b, read_at: 'x' },
      { id: 3, issue: a, read_at: 'x' },
    ]);
    expect(groups.map((g) => [g.subject.id, g.items.map((n) => n.id), g.unread])).toEqual([
      ['a', [1, 3], 1],
      ['b', [2], 0],
    ]);
  });
});

describe('nothing said twice', () => {
  const n = (extra) => ({ actor: { display_name: 'Grace' }, events: 1, ...extra });
  it('does not repeat the status after moved it to done', () => {
    expect(describeNotification(n({ reasons: ['updated', 'resolved'], fields: ['status'] })).more).toBe('');
    expect(describeNotification(n({ reasons: ['updated', 'resolved'], fields: ['status', 'assignee'] }))).toMatchObject({ text: 'moved it to done', more: 'also changed assignee' });
  });
  it('drops the status also when moved it to done is not the lead', () => {
    expect(describeNotification(n({ reasons: ['assigned', 'resolved', 'updated'], fields: ['status'] })).more).toBe('also moved it to done');
    expect(describeNotification(n({ reasons: ['assigned', 'resolved', 'updated', 'commented'], fields: ['status', 'priority'] })).more).toBe('also moved it to done, commented, changed priority');
  });
  it('does not add commented to a mention in a comment', () => {
    expect(describeNotification(n({ reasons: ['commented', 'mentioned'], comment_id: 'c1' }))).toMatchObject({ text: 'mentioned you in a comment', more: '' });
    expect(describeNotification(n({ reasons: ['commented', 'mentioned'] })).more).toBe('also commented');
  });
});

describe('personal spaces', () => {
  const later = new Date(Date.now() + 60_000).toISOString();
  const opened = { id: 1, issue: null, actor: ada, reasons: ['space_opened'], events: 1, space: { id: 's', reason: 'ticket 7', access_expires_at: later } };
  const given = { id: 2, issue: null, actor: null, reasons: ['space_reassigned'], events: 1, space: { id: 's', reason: null, access_expires_at: null } };

  it('says who opened it, why and until when', () => {
    expect(describeNotification(opened)).toMatchObject({ who: 'Ada', text: 'opened your personal space to read it', quote: 'ticket 7' });
    expect(describeNotification(opened).more).toMatch(/^They can read it until /);
    const over = { ...opened, space: { ...opened.space, access_expires_at: '2020-01-01T00:00:00Z' } };
    expect(describeNotification(over).more).toMatch(/^They could read it until /);
  });
  it('names an administrator it cannot name', () => {
    expect(describeNotification(given)).toMatchObject({ who: 'An administrator', more: '', quote: '' });
    expect(describeNotification(given).text).toContain('gave your personal space to someone else');
  });
  it('leads to the space as long as it is yours', () => {
    expect(subjectOf(opened, { id: 's', name: 'ada' })).toMatchObject({ home: '/u/ada', href: '/u/ada', title: 'Your personal space' });
    expect(subjectOf(opened, { id: 'other', name: 'ada' })).toMatchObject({ home: null, href: '/u', title: 'Your former personal space' });
  });
  it('stand beside those about issues', () => {
    const issue = { id: 3, issue: { id: 'i', key: 'OXI-1', summary: 'Fix it' }, comment_id: 'c', read_at: null };
    const groups = groupBySubject([opened, issue, given]);
    expect(groups.map((g) => g.items.map((n) => n.href))).toEqual([['/u', '/u'], ['/issues/OXI-1#comment-c']]);
  });
});

describe('mentions in pages', () => {
  const page = { id: 'g', short_id: 'p4x8w2nc', title: 'Backups\u202E', path: '/projects/OPS/pages/backups-p4x8w2nc', project: { id: 'p', key: 'OPS', name: 'Operations' }, space: null, ancestors: [] };
  const n = { id: 1, issue: null, space: null, page, more_pages: [], more_pages_count: 0, actor: ada, reasons: ['mentioned'], fields: [], comment_id: null, events: 1, comments: 0, read_at: null };

  it('lead to the page', () => {
    expect(describeNotification(n)).toEqual({ who: 'Ada', text: 'mentioned you', more: '' });
    expect(subjectOf(n)).toEqual({ id: 'g', title: 'Backups', page, home: page.path, href: page.path });
  });
  it('say how many other pages an entry stands for', () => {
    expect(describeNotification({ ...n, more_pages_count: 1, events: 2 }).text).toBe('mentioned you here and once more');
    expect(describeNotification({ ...n, more_pages_count: 1234, events: 1235 })).toMatchObject({ text: 'mentioned you here and 1,234 times more', more: '' });
  });
  it('make sense without a page that can be named, each on its own', () => {
    const [a, b] = [{ ...n, page: null, more_pages_count: 1, events: 21 }, { ...n, id: 2, page: null, more_pages_count: 40, events: 60 }];
    expect(describeNotification(a)).toEqual({ who: 'Ada', text: 'mentioned you once in pages', more: '' });
    expect(describeNotification(b)).toEqual({ who: 'Ada', text: 'mentioned you 40 times in pages', more: '' });
    expect(groupBySubject([a, b]).map((g) => [g.subject.title, g.items[0].href])).toEqual([['Several pages', null], ['Several pages', null]]);
  });
  it('are counted up to where the server counts', () => {
    expect([1, 999, 1000].map(unreadText)).toEqual(['1 unread', '999 unread', '1,000 or more unread']);
  });
  it('stand beside those about issues', () => {
    const issue = { id: 3, issue: { id: 'i', key: 'OXI-1', summary: 'Fix it' }, page: null, space: null, comment_id: null, read_at: null };
    expect(groupBySubject([n, issue]).map((g) => g.subject.title)).toEqual(['Backups', 'Fix it']);
  });
});
