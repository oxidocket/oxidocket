// Calendar days (due dates): plain `YYYY-MM-DD` strings, handled in local
// time so a date never shifts by a day across time zones.

const pad = (n) => String(n).padStart(2, '0');

/** @param {Date} d */
export const isoDate = (d) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;

/** A local Date for `YYYY-MM-DD`, or null if it isn't a real day. */
export function parseIso(iso) {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso ?? '');
  if (!m) return null;
  const d = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
  return isoDate(d) === iso ? d : null;
}

export function addDays(iso, n) {
  const d = parseIso(iso);
  d.setDate(d.getDate() + n);
  return isoDate(d);
}

/** The Monday after `now` (a week out if today is Monday). */
export function nextMonday(now = new Date()) {
  const d = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  d.setDate(d.getDate() + (((8 - d.getDay()) % 7) || 7));
  return isoDate(d);
}

const DAY = 86400000;
const rtf = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' });

/**
 * "Dec 4 · in 3 days", flagged overdue when past and not done.
 * @param {string|null} iso @param {{ now?: Date, done?: boolean }} [opts]
 */
export function describeDue(iso, { now = new Date(), done = false } = {}) {
  const d = parseIso(iso);
  if (!d) return { text: 'None', overdue: false };
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const days = Math.round((d - today) / DAY);
  const relative = Math.abs(days) < 7 * 8 ? rtf.format(days, 'day') : rtf.format(Math.round(days / 30), 'month');
  const sameYear = d.getFullYear() === now.getFullYear();
  const label = d.toLocaleDateString(undefined, { month: 'short', day: 'numeric', ...(sameYear ? {} : { year: 'numeric' }) });
  return { text: `${label} · ${relative}`, label, relative, overdue: days < 0 && !done };
}

/**
 * Weeks (Monday first) covering a month, for a calendar grid.
 * @param {number} year @param {number} month 0-11
 */
export function monthGrid(year, month) {
  const first = new Date(year, month, 1);
  const start = new Date(year, month, 1 - ((first.getDay() + 6) % 7));
  const weeks = [];
  const d = new Date(start);
  do {
    const week = [];
    for (let i = 0; i < 7; i++) {
      week.push({ iso: isoDate(d), inMonth: d.getMonth() === month });
      d.setDate(d.getDate() + 1);
    }
    weeks.push(week);
  } while (d.getMonth() === month);
  return weeks;
}
