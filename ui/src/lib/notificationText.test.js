// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { describeNotification, eventCount, fieldList, groupByIssue, sortReasons } from './notificationText.js';

const ada = { display_name: 'Ada', username: 'ada' };

describe('describeNotification', () => {
  it('leads with the most important reason', () => {
    expect(describeNotification({ actor: ada, reasons: ['commented', 'mentioned'], comment_id: 'c', events: 1 })).toEqual({
      who: 'Ada',
      text: 'mentioned you in a comment',
      more: '',
    });
    expect(describeNotification({ actor: ada, reasons: ['assigned'], events: 1 }).text).toBe('assigned it to you');
    expect(describeNotification({ actor: ada, reasons: ['space_imported'], events: 1 }).text).toBe('imported your personal space from an archive');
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
  it('groups by issue in first-seen order', () => {
    const a = { id: 'a' };
    const b = { id: 'b' };
    const groups = groupByIssue([
      { id: 1, issue: a, read_at: null },
      { id: 2, issue: b, read_at: 'x' },
      { id: 3, issue: a, read_at: 'x' },
    ]);
    expect(groups.map((g) => [g.issue.id, g.items.map((n) => n.id), g.unread])).toEqual([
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
