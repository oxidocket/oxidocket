// Presentation helpers for the admin console.

/** Where `Check.docs` paths (e.g. `operations.md#metrics`) resolve. */
export const DOCS_ROOT = 'https://github.com/oxidocket/oxidocket/blob/main/docs/';

/** A docs link for a doctor check, or null for anything that isn't a plain relative docs path. */
export function docsUrl(path) {
  if (typeof path !== 'string' || !/^[\w./-]+(#[\w-]+)?$/.test(path) || path.includes('..')) return null;
  return DOCS_ROOT + path;
}

/** Split `text with `code` spans` into segments, so hints render code without HTML. */
export function codeSegments(text = '') {
  return String(text)
    .split(/(`[^`]+`)/)
    .filter(Boolean)
    .map((s) => (s.length > 2 && s.startsWith('`') && s.endsWith('`') ? { code: true, text: s.slice(1, -1) } : { code: false, text: s }));
}

const UNITS = ['bytes', 'KB', 'MB', 'GB', 'TB'];
/** 9208335 -> "8.8 MB" */
export function formatBytes(n) {
  if (!Number.isFinite(n) || n < 0) return '–';
  let i = 0;
  let v = n;
  while (v >= 1024 && i < UNITS.length - 1) {
    v /= 1024;
    i++;
  }
  return i === 0 ? `${v} bytes` : `${v < 10 ? v.toFixed(1) : Math.round(v)} ${UNITS[i]}`;
}

/** 93784 -> "1 day 2 hours"; the two largest units. */
export function formatDuration(secs) {
  if (!Number.isFinite(secs) || secs < 0) return '–';
  if (secs < 60) return `${Math.round(secs)} seconds`;
  const parts = [
    ['day', Math.floor(secs / 86400)],
    ['hour', Math.floor((secs % 86400) / 3600)],
    ['minute', Math.floor((secs % 3600) / 60)],
  ];
  const first = parts.findIndex(([, n]) => n > 0);
  return parts
    .slice(first, first + 2)
    .filter(([, n]) => n > 0)
    .map(([u, n]) => `${n} ${u}${n === 1 ? '' : 's'}`)
    .join(' ');
}

const nf = typeof Intl !== 'undefined' ? new Intl.NumberFormat() : null;
export const formatCount = (n) => (n == null ? '–' : (nf?.format(n) ?? String(n)));

const dayKey = (d) => `${d.getFullYear()}-${d.getMonth()}-${d.getDate()}`;

/** "Today", "Yesterday", "Monday, 3 March" (with the year when it isn't this year). */
export function dayLabel(iso, now = new Date()) {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  const yesterday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
  if (dayKey(d) === dayKey(now)) return 'Today';
  if (dayKey(d) === dayKey(yesterday)) return 'Yesterday';
  return d.toLocaleDateString(undefined, { weekday: 'long', day: 'numeric', month: 'long', ...(d.getFullYear() === now.getFullYear() ? {} : { year: 'numeric' }) });
}

/** Group time-ordered items by local day: [{ label, items }]. */
export function groupByDay(items, at = (x) => x.at, now = new Date()) {
  const groups = [];
  for (const item of items) {
    const label = dayLabel(at(item), now);
    if (groups.at(-1)?.label !== label) groups.push({ label, items: [] });
    groups.at(-1).items.push(item);
  }
  return groups;
}

/** "1 user" / "3 users" */
export const plural = (n, one, many = `${one}s`) => `${formatCount(n)} ${n === 1 ? one : many}`;
