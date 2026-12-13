// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { capacityNote, daysLeft, sprintDates, sprintTotals } from './sprints.js';

describe('sprints', () => {
  it('counts the days left, inclusive of today, and past the end as overdue', () => {
    expect(daysLeft({ end_date: '2026-12-10' }, '2026-12-01')).toBe(10);
    expect(daysLeft({ end_date: '2026-12-01' }, '2026-12-01')).toBe(1);
    expect(daysLeft({ end_date: '2026-11-29' }, '2026-12-01')).toBe(-2);
    expect(daysLeft({ end_date: null }, '2026-12-01')).toBeNull();
  });

  it('describes the dates', () => {
    expect(sprintDates({ start_date: '2026-11-24', end_date: '2026-12-07' }, '2026-12-01')).toBe('Nov 24 – Dec 7 · 7 days left');
    expect(sprintDates({ start_date: '2026-11-24', end_date: '2026-12-01' }, '2026-12-01')).toBe('Nov 24 – Dec 1 · last day');
    expect(sprintDates({ start_date: '2026-11-10', end_date: '2026-11-23' }, '2026-12-01')).toBe('Nov 10 – Nov 23 · ended 8 days ago');
    expect(sprintDates({ start_date: null, end_date: null }, '2026-12-01')).toBe('No dates yet');
    expect(sprintDates({ start_date: '2026-11-10', end_date: '2026-11-23', state: 'closed' }, '2026-12-01')).toBe('Nov 10 – Nov 23');
  });

  it('adds up done work from the columns whose statuses are all done', () => {
    const model = {
      columns: [
        { id: 'a', status_ids: ['todo'], count: 3, points: 5 },
        { id: 'b', status_ids: ['doing'], count: 2, points: 8 },
        { id: 'c', status_ids: ['done'], count: 4, points: 13 },
      ],
      lookups: { statuses: { todo: { category: 'todo' }, doing: { category: 'in_progress' }, done: { category: 'done' } } },
    };
    expect(sprintTotals(model)).toEqual({ count: 9, done: 4, points: 26, donePoints: 13 });
  });

  it('compares planned points with recent velocity', () => {
    expect(capacityNote(30, { average_completed_points: 25, sprints: [{}, {}, {}] })).toEqual({ tone: 'warn', text: '30 points planned; the last 3 sprints averaged 25' });
    expect(capacityNote(20, { average_completed_points: 25, sprints: [{}] })).toEqual({ tone: 'ok', text: '20 points planned; the last sprint completed 25' });
    expect(capacityNote(20, { average_completed_points: 0, sprints: [] })).toBeNull();
  });
});
