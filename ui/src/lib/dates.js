// SPDX-License-Identifier: MPL-2.0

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

const WEEKDAYS = ['sun', 'mon', 'tue', 'wed', 'thu', 'fri', 'sat'];
const MONTHS = ['jan', 'feb', 'mar', 'apr', 'may', 'jun', 'jul', 'aug', 'sep', 'oct', 'nov', 'dec'];
const UNIT_DAYS = { d: 1, day: 1, days: 1, w: 7, week: 7, weeks: 7 };

/** A real day as `YYYY-MM-DD`, or null. */
function makeDate(y, m, d) {
  if (y < 1970 || y > 9999) return null;
  return parseIso(`${y}-${pad(m)}-${pad(d)}`) ? `${y}-${pad(m)}-${pad(d)}` : null;
}

/** Month and day without a year: the next time that date comes round. */
function upcoming(today, m, d) {
  const y = today.getFullYear();
  const iso = makeDate(y, m, d);
  if (iso && iso >= isoDate(today)) return iso;
  return makeDate(y + 1, m, d);
}

const monthOf = (word) => {
  const i = MONTHS.indexOf(word.slice(0, 3));
  return i >= 0 && MONTHS[i].startsWith(word.slice(0, 3)) && /^[a-z]{3,9}$/.test(word) ? i + 1 : 0;
};

/**
 * A typed due date: "today", "tomorrow", "in 3 days", "+2w", "fri", "next fri",
 * "next week", "12/25", "12/25/2027", "2027-01-15", "dec 25", "25 dec",
 * "January 5 2027". Without a year, the next such date. Null if not a date.
 * @param {string} text @param {{ now?: Date }} [opts]
 */
export function parseTypedDate(text, { now = new Date() } = {}) {
  const t = String(text ?? '').trim().toLowerCase().replace(/\s+/g, ' ');
  if (!t) return null;
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const todayIso = isoDate(today);
  if (t === 'today') return todayIso;
  if (t === 'tomorrow') return addDays(todayIso, 1);
  if (t === 'yesterday') return addDays(todayIso, -1);
  if (t === 'next week') return nextMonday(today);

  let m = /^(?:in )?\+?(\d{1,3}) ?(d|days?|w|weeks?)$/.exec(t);
  if (m) return addDays(todayIso, Number(m[1]) * UNIT_DAYS[m[2]]);

  m = /^(next )?([a-z]+)$/.exec(t);
  if (m) {
    const day = WEEKDAYS.findIndex((w) => m[2].startsWith(w) && /^[a-z]{3,9}$/.test(m[2]));
    if (day >= 0) {
      const ahead = ((day - today.getDay() + 7) % 7) || 7;
      // "next fri" means the coming Friday, as most people say it.
      return addDays(todayIso, ahead);
    }
    return null;
  }

  m = /^(\d{4})-(\d{1,2})-(\d{1,2})$/.exec(t);
  if (m) return makeDate(+m[1], +m[2], +m[3]);

  // Numeric: month/day (or day/month when the first can't be a month).
  m = /^(\d{1,2})[/.](\d{1,2})(?:[/.](\d{4}))?$/.exec(t);
  if (m) {
    let [a, b] = [+m[1], +m[2]];
    if (a > 12 && b <= 12) [a, b] = [b, a];
    return m[3] ? makeDate(+m[3], a, b) : upcoming(today, a, b);
  }

  // Words: "dec 25", "25 dec", "january 5 2027", "5 january 2027".
  m = /^([a-z]+) (\d{1,2})(?:,? (\d{4}))?$/.exec(t) ?? /^(\d{1,2}) ([a-z]+)(?: (\d{4}))?$/.exec(t);
  if (m) {
    const [word, day] = /^\d/.test(m[1]) ? [m[2], +m[1]] : [m[1], +m[2]];
    const month = monthOf(word);
    if (!month) return null;
    return m[3] ? makeDate(+m[3], month, day) : upcoming(today, month, day);
  }
  return null;
}
