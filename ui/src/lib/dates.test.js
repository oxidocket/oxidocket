// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { addDays, describeDue, isoDate, monthGrid, nextMonday, parseIso, parseTypedDate } from './dates.js';

// A Wednesday.
const now = new Date(2026, 11, 2, 15, 30);

describe('dates', () => {
  it('formats and parses calendar days without time zones creeping in', () => {
    expect(isoDate(now)).toBe('2026-12-02');
    expect(isoDate(parseIso('2026-01-31'))).toBe('2026-01-31');
    expect(parseIso('nope')).toBeNull();
    expect(parseIso('2026-02-30')).toBeNull();
  });

  it('offers the usual shortcuts', () => {
    expect(addDays('2026-12-31', 1)).toBe('2027-01-01');
    expect(nextMonday(now)).toBe('2026-12-07');
    expect(nextMonday(new Date(2026, 11, 7))).toBe('2026-12-14');
  });

  it('describes a due date relative to today', () => {
    expect(describeDue(null, { now })).toEqual({ text: 'None', overdue: false });
    expect(describeDue('2026-12-02', { now })).toMatchObject({ relative: 'today', overdue: false });
    expect(describeDue('2026-12-03', { now })).toMatchObject({ relative: 'tomorrow' });
    expect(describeDue('2026-12-05', { now })).toMatchObject({ relative: 'in 3 days', overdue: false });
    expect(describeDue('2026-11-30', { now })).toMatchObject({ relative: '2 days ago', overdue: true });
    // Done issues are never overdue.
    expect(describeDue('2026-11-30', { now, done: true }).overdue).toBe(false);
    expect(describeDue('2026-12-05', { now }).text).toMatch(/Dec 5/);
  });

  it('lays out a month as whole weeks starting on Monday', () => {
    const weeks = monthGrid(2026, 11);
    expect(weeks[0][0]).toEqual({ iso: '2026-11-30', inMonth: false });
    expect(weeks[0][1]).toEqual({ iso: '2026-12-01', inMonth: true });
    expect(weeks.every((w) => w.length === 7)).toBe(true);
    expect(weeks.at(-1).at(-1).iso).toBe('2027-01-03');
  });
});

describe('parseTypedDate', () => {
  // `now` is Wednesday, Dec 2 2026.
  const p = (t) => parseTypedDate(t, { now });

  it('understands words and offsets', () => {
    expect(p('today')).toBe('2026-12-02');
    expect(p('Tomorrow')).toBe('2026-12-03');
    expect(p('yesterday')).toBe('2026-12-01');
    expect(p('in 3 days')).toBe('2026-12-05');
    expect(p('+2w')).toBe('2026-12-16');
    expect(p('10d')).toBe('2026-12-12');
    expect(p('next week')).toBe('2026-12-07');
  });

  it('understands weekdays as the coming one, with or without "next"', () => {
    expect(p('fri')).toBe('2026-12-04');
    expect(p('Friday')).toBe('2026-12-04');
    expect(p('next fri')).toBe('2026-12-04');
    expect(p('wed')).toBe('2026-12-09');
  });

  it('understands dates, picking the next occurrence when the year is left out', () => {
    expect(p('12/25')).toBe('2026-12-25');
    expect(p('11/30')).toBe('2027-11-30');
    expect(p('12/25/2027')).toBe('2027-12-25');
    expect(p('2027-01-15')).toBe('2027-01-15');
    expect(p('dec 25')).toBe('2026-12-25');
    expect(p('25 Dec')).toBe('2026-12-25');
    expect(p('January 5 2027')).toBe('2027-01-05');
    expect(p('31/12')).toBe('2026-12-31');
  });

  it('rejects nonsense and impossible dates', () => {
    for (const t of ['', 'soon', '2/30', '13/13', 'next blursday', '99999-01-01']) expect(p(t)).toBeNull();
  });
});
