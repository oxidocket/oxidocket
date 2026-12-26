// SPDX-License-Identifier: MPL-2.0

// Numbers and dates as people write them in a table: `1.234,50 €`, `−3 %`,
// `1.5 GB`, `2h 30m`, `(40)`, `5. März 2026`, `03/14/26 2:30 PM`. What a cell
// means can depend on the others (`1,234` beside `5,5`), so a whole column is
// read at once. The result is the same for every reader, whatever their
// language: an author's order must not change with who looks at it.

/** Longer texts are prose. It also bounds the work for one cell. */
const LONGEST = 60;

/** Digits of all scripts as 0-9, and one kind of space and minus. */
export function plainDigits(text) {
  if (/^[\x20-\x7e]*$/.test(text)) return text;
  return text
    .replace(/\p{Nd}/gu, (c) => {
      const code = c.codePointAt(0);
      let value = 0;
      while (value < 9 && /\p{Nd}/u.test(String.fromCodePoint(code - value - 1))) value++;
      return code < 58 ? c : String(value);
    })
    .replace(/\s+/g, ' ')
    .replace(/[\u2212\uff0d]/g, '-')
    .replace(/\u066b/g, '.')
    .replace(/\u066c/g, ',')
    .replace(/\uff05|\u066a/g, '%');
}

// ---- numbers --------------------------------------------------------------

// Units that measure the same thing, in terms of the first with 1. The empty
// unit belongs to the counts: `950`, `1.2k`.
const FAMILIES = [
  { '': 1, k: 1e3, m: 1e6, mn: 1e6, mio: 1e6, b: 1e9, bn: 1e9, mrd: 1e9 },
  { s: 1, ms: 1e-3, µs: 1e-6, us: 1e-6, ns: 1e-9, sec: 1, secs: 1, second: 1, seconds: 1, m: 60, min: 60, mins: 60, minute: 60, minutes: 60, h: 3600, hr: 3600, hrs: 3600, hour: 3600, hours: 3600, d: 86400, day: 86400, days: 86400, w: 604800, wk: 604800, week: 604800, weeks: 604800, month: 2629800, months: 2629800, y: 31557600, yr: 31557600, year: 31557600, years: 31557600 },
  { b: 1, byte: 1, bytes: 1, kb: 1e3, mb: 1e6, gb: 1e9, tb: 1e12, pb: 1e15, kib: 2 ** 10, mib: 2 ** 20, gib: 2 ** 30, tib: 2 ** 40, pib: 2 ** 50 },
  { m: 1, mm: 1e-3, cm: 1e-2, km: 1e3 },
  { g: 1, mg: 1e-3, kg: 1e3, t: 1e6 },
  { l: 1, ml: 1e-3, cl: 1e-2 },
  { hz: 1, khz: 1e3, mhz: 1e6, ghz: 1e9 },
];
const TIME = FAMILIES[1];

const CURRENCY = String.raw`(?:[A-Za-z]{0,3}\p{Sc}|[A-Z]{3}(?![A-Za-z-])|kr\.?|Rs\.?)`;
const DIGITS = String.raw`\d(?:[\d.,'’ ]*\d)?|[.,]\d+`;
const NUMBER = new RegExp(String.raw`^[~≈<>≤≥±#]?=? ?(\()? ?([-+–]?) ?(?:${CURRENCY})? ?([-+–]?)(${DIGITS})(?:e([-+]?\d{1,3}))? ?([\p{L}%‰°\p{Sc}][\p{L}°²³/.]{0,14})?(\))?$`, 'u');
const DURATION = /^(?:\d+(?:[.,]\d+)? ?[a-z]+\.?,? ?){2,}$/i;

/** One cell as `{ digits, scale, unit, bare }`, or null. `bare`: nothing but the number. */
function numberIn(text) {
  if (!text || text.length > LONGEST || !/\d/.test(text)) return null;
  if (DURATION.test(text)) {
    let seconds = 0;
    for (const [, amount, unit] of text.matchAll(/(\d+(?:[.,]\d+)?) ?([a-z]+)/gi)) seconds += Number(amount.replace(',', '.')) * (TIME[unit.toLowerCase()] ?? NaN);
    return Number.isNaN(seconds) ? null : { digits: String(seconds), scale: 1, unit: 's' };
  }
  const m = NUMBER.exec(text);
  if (!m || !!m[1] !== !!m[7]) return null;
  const [, bracket, before, after, digits, power, unit = ''] = m;
  const negative = bracket || /[-–]/.test(before + after);
  return { digits, scale: (negative ? -1 : 1) * 10 ** Number(power ?? 0), bare: /^[\d.]+$/.test(text), unit: /\p{Sc}/u.test(unit) || /^[A-Z]{3}$/.test(unit) ? '' : unit.toLowerCase().replace(/\.$/, '') };
}

/** Which of `.` and `,` is the decimal mark in these numbers: what can only be read one way decides. */
function decimalMark(numbers) {
  let votes = 0;
  for (const { digits } of numbers) {
    const [point, comma] = [digits.lastIndexOf('.'), digits.lastIndexOf(',')];
    if (point < 0 && comma < 0) continue;
    const last = Math.max(point, comma);
    let isDecimal = point >= 0 && comma >= 0;
    if (!isDecimal) {
      const single = digits.indexOf(digits[last]) === last;
      const [whole, rest] = [digits.slice(0, last), digits.slice(last + 1)];
      if (single && rest.length === 3 && whole.length <= 3 && whole !== '0' && whole) continue;
      isDecimal = single;
    }
    votes += (digits[last] === '.') === isDecimal ? 1 : -1;
  }
  return votes < 0 ? ',' : '.';
}

const GROUPED = /^\d{1,3}(?:([.,'’ ])\d{3})(?:\1\d{3})*$|^\d{1,2}(?:,\d{2})+,\d{3}$/;

/** `1.234,5` with `,` for the decimal mark: 1234.5. Null if it is no number (`1.10.2`, a phone number). */
function valueOf(digits, mark) {
  const at = digits.lastIndexOf(mark);
  const [whole, rest] = at < 0 ? [digits, ''] : [digits.slice(0, at), digits.slice(at + 1)];
  if (/\D/.test(rest) || whole.includes(mark) || !(/^\d*$/.test(whole) || GROUPED.test(whole))) return null;
  return Number(`${whole.replace(/\D/g, '') || 0}.${rest || 0}`);
}

/** A column where `1.10` comes after `1.9`: nobody pads one decimal and not the other. */
function looksLikeVersions(found) {
  const decimals = found.filter((cell) => cell.bare).map(({ digits }) => /^\d+\.(\d+)$/.exec(digits)?.[1]).filter(Boolean);
  const shortest = decimals.reduce((least, d) => Math.min(least, d.length), Infinity);
  return decimals.some((d) => d.endsWith('0') && d.length > shortest);
}

/**
 * The numbers in a column's texts, or null where there is none. With `loose`,
 * the first number of a text that is more than one (`about 5 of 9`).
 * `fits`: whether this reads as a column of numbers.
 */
export function readNumbers(texts, loose = false) {
  const cells = texts.map((text) => numberIn(text));
  const found = cells.filter(Boolean);
  const mark = decimalMark(found);
  const units = [...new Set(found.map(({ unit }) => unit))];
  const named = units.filter(Boolean);
  const family = units.length > 1 ? FAMILIES.find((f) => (named.length === 1 && f !== FAMILIES[0] ? false : named.every((unit) => Object.hasOwn(f, unit)))) : null;
  const values = cells.map((cell, i) => {
    const value = cell && valueOf(cell.digits, mark);
    if (value !== null) return value * cell.scale * (family?.[cell.unit] ?? 1);
    const first = loose && /(?:(?<![\p{L}\d])-)?\d[\d,]*(?:\.\d+)?/u.exec(texts[i]);
    return first ? Number(first[0].replaceAll(',', '')) : null;
  });
  return { values, fits: (!!family || named.length <= 2) && !looksLikeVersions(found) };
}

// ---- dates ----------------------------------------------------------------

// Languages whose months are known; where two disagree, the first counts.
const LANGUAGES = ['en', 'de', 'fr', 'es', 'it', 'pt', 'nl', 'sv', 'da', 'nb', 'fi', 'pl', 'cs', 'sk', 'hu', 'ro', 'tr', 'id', 'ru', 'uk', 'bg', 'el', 'ca'];
const bare = (word) => word.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase().replace(/\.$/, '');
let months = null;

/** Every name of a month, also inflected (`stycznia`) and cut short (`sept`), with its number. */
function monthNames() {
  if (months) return months;
  months = new Map();
  for (const language of LANGUAGES) {
    const own = new Map();
    const names = [{ month: 'long' }, { month: 'short' }, { day: 'numeric', month: 'long' }, { day: 'numeric', month: 'short' }].flatMap((options) => {
      const format = new Intl.DateTimeFormat(language, { ...options, timeZone: 'UTC', calendar: 'gregory' });
      return Array.from({ length: 12 }, (_, m) => [bare(format.formatToParts(Date.UTC(2026, m, 1)).find((part) => part.type === 'month').value), m + 1]);
    });
    for (const [name, month] of names) {
      for (let end = 3; end < name.length; end++) {
        const start = name.slice(0, end);
        own.set(start, (own.get(start) ?? month) === month ? month : 0);
      }
    }
    for (const [name, month] of names) if (/^\p{L}+$/u.test(name)) own.set(name, month);
    for (const [name, month] of own) if (month && !months.has(name)) months.set(name, month);
  }
  return months;
}

const CLOCK = /(?:[T ]|, ?| at )(\d{1,2}):(\d{2})(?::(\d{2})(?:[.,]\d+)?)?(?: ?([ap])\.?m\.?)?(?: ?(?:Z|UTC|([-+])(\d{2}):?(\d{2})))?$/i;
const FILLERS = new Set(['of', 'the', 'de', 'del', 'den', 'le', 'di']);
const fullYear = (text) => (text.length > 2 ? Number(text) : Number(text) + (Number(text) < 70 ? 2000 : 1900));

/** The day in a text as `{ y, m, d }`, or `{ y, a, b }` when the order of day and month is still open; null if there is none. */
function dayIn(text) {
  let m = /^(\d{4})([-/.]) ?(\d{1,2})\2 ?(\d{1,2})\.?$/.exec(text) ?? /^(\d{4})([-/])(\d{1,2})$/.exec(text) ?? /^(\d{4}) ?([年년]) ?(\d{1,2}) ?[月월](?: ?(\d{1,2}) ?[日일])?$/.exec(text);
  if (m) return { y: Number(m[1]), m: Number(m[3]), d: Number(m[4] ?? 1) };
  m = /^(\d{1,2})([-/.]) ?(\d{1,2})\2 ?(\d{4}|\d{2})$/.exec(text);
  if (m) return m[2] === '.' ? { y: fullYear(m[4]), m: Number(m[3]), d: Number(m[1]) } : { y: fullYear(m[4]), a: Number(m[1]), b: Number(m[3]) };
  m = /^Q([1-4])[ /-]?(\d{4})$/i.exec(text) ?? /^(\d{4})[ /-]?Q([1-4])$/i.exec(text);
  if (m) return m[1].length === 4 ? { y: Number(m[1]), m: 3 * Number(m[2]) - 2, d: 1 } : { y: Number(m[2]), m: 3 * Number(m[1]) - 2, d: 1 };
  // With the name of a month: `Mon, 5 March 2026`, `March 5th`, `5. März 26`.
  const tokens = text.split(/[ ,./-]+/).filter((token) => token && !FILLERS.has(token.toLowerCase()));
  if (tokens.length < 2 || tokens.length > 4 || !/\d/.test(text)) return null;
  const words = tokens.filter((token) => /^\p{L}/u.test(token));
  const numbers = tokens.map((token) => /^(\d{1,4})(?:st|nd|rd|th|er|[ºª])?$/i.exec(token)?.[1]).filter(Boolean);
  if (words.length + numbers.length !== tokens.length || numbers.length > 2 || words.length > 2) return null;
  const month = monthNames().get(bare(words.at(-1) ?? ''));
  // Another word can only be the weekday before it all.
  if (!month || (words.length === 2 && words[0] !== tokens[0])) return null;
  const year = numbers.find((n) => n.length === 4) ?? (numbers.length === 2 && tokens.at(-1).startsWith(numbers[1]) ? numbers[1] : null);
  const day = numbers.find((n) => n !== year || (year.length < 3 && n === numbers[0]));
  if (year === null && numbers.length === 2) return null;
  return { y: year === null ? null : fullYear(year), m: month, d: Number(day ?? 1) };
}

/**
 * The points in time in a column's texts, in milliseconds; null where there is
 * none. `03/04/2026` is the day of the month first if any cell can only be
 * read so, else the month, as for a typed due date (lib/dates.js).
 */
export function readDates(texts) {
  const cells = texts.map((text) => {
    if (!text || text.length > LONGEST || !/\d/.test(text)) return null;
    const clock = CLOCK.exec(text);
    const day = dayIn((clock ? text.slice(0, clock.index) : text).trim().replace(/,$/, ''));
    if (!day) return null;
    let minutes = 0;
    if (clock) {
      const [, h, min, , half, sign, zh, zm] = clock;
      minutes = ((Number(h) % (half ? 12 : 24)) + (/p/i.test(half ?? '') ? 12 : 0)) * 60 + Number(min);
      if (sign) minutes -= (sign === '-' ? -1 : 1) * (Number(zh) * 60 + Number(zm));
    }
    return { ...day, time: minutes * 60_000 + Number(clock?.[3] ?? 0) * 1000 };
  });
  const dayFirst = cells.some((cell) => cell?.a > 12);
  // Days without a year have an order among themselves only.
  const yearless = !cells.some((cell) => cell && cell.y !== null);
  return cells.map((cell) => {
    if (!cell || (cell.y === null && !yearless)) return null;
    const { y, a, b, time } = cell;
    const [m, d] = a === undefined ? [cell.m, cell.d] : (dayFirst && b <= 12) || a > 12 ? [b, a] : [a, b];
    const date = new Date(Date.UTC(y ?? 2000, m - 1, d));
    return date.getUTCMonth() === m - 1 && date.getUTCDate() === d ? date.getTime() + time : null;
  });
}
