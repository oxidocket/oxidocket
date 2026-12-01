import { describe, expect, it } from 'vitest';
import { addDays, describeDue, isoDate, monthGrid, nextMonday, parseIso } from './dates.js';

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
