// SPDX-License-Identifier: MPL-2.0

// Issue list filters: the URL query is the source of truth, so filtered views
// are shareable and survive reloads. Pure functions; see issueFilters.test.js.
//
// URL keys (comma-separated lists): status (ids), category, assignee
// (`me` | `unassigned` | user ids), type (ids), label, q, order.

export const ORDERS = [
  { id: 'rank', label: 'Rank' },
  { id: 'created', label: 'Newest' },
  { id: 'updated', label: 'Recently updated' },
];
export const CATEGORIES = [
  { id: 'todo', label: 'To do' },
  { id: 'in_progress', label: 'In progress' },
  { id: 'done', label: 'Done' },
];
const LIST_KEYS = ['status', 'category', 'assignee', 'type', 'label'];
export const FILTER_KEYS = [...LIST_KEYS, 'q', 'order'];
const DEFAULT_ORDER = 'rank';

/** @typedef {{ status: string[], category: string[], assignee: string[], type: string[], label: string[], q: string, order: string }} Filters */

const splitList = (v) => [...new Set(String(v ?? '').split(',').map((s) => s.trim()).filter(Boolean))];

/** @returns {Filters} */
export function emptyFilters() {
  return { status: [], category: [], assignee: [], type: [], label: [], q: '', order: DEFAULT_ORDER };
}

/** @param {Record<string,string>} query @returns {Filters} */
export function parseFilters(query = {}) {
  const f = emptyFilters();
  for (const k of LIST_KEYS) f[k] = splitList(query[k]);
  f.category = f.category.filter((c) => CATEGORIES.some((x) => x.id === c));
  f.q = String(query.q ?? '').trim();
  f.order = ORDERS.some((o) => o.id === query.order) ? query.order : DEFAULT_ORDER;
  return f;
}

/**
 * The URL query for `filters`, keeping unrelated keys of `base` (e.g. the open issue).
 * Empty values and the default order are left out, so a clean view has a clean URL.
 * @param {Filters} filters @param {Record<string,string>} [base]
 */
export function filtersToQuery(filters, base = {}) {
  const out = Object.fromEntries(Object.entries(base).filter(([k]) => !FILTER_KEYS.includes(k)));
  for (const k of LIST_KEYS) if (filters[k]?.length) out[k] = splitList(filters[k].join(',')).join(',');
  if (filters.q?.trim()) out.q = filters.q.trim();
  if (filters.order && filters.order !== DEFAULT_ORDER) out.order = filters.order;
  return out;
}

/** `?a=1&b=2` (or '') from a query object, in a stable key order. */
export function toSearch(query) {
  const params = new URLSearchParams();
  for (const k of Object.keys(query).sort()) if (query[k] !== undefined && query[k] !== '') params.set(k, query[k]);
  const s = params.toString();
  return s ? `?${s}` : '';
}

/** Query string for `GET /projects/{key}/issues`. */
export function apiQuery(filters, { limit = 100, cursor } = {}) {
  const q = filtersToQuery(filters);
  const params = new URLSearchParams();
  for (const k of [...LIST_KEYS, 'q']) if (q[k]) params.set(k, q[k]);
  params.set('order', filters.order || DEFAULT_ORDER);
  params.set('limit', String(limit));
  if (cursor) params.set('cursor', cursor);
  return `?${params}`;
}

/** How many filters are narrowing the list (order doesn't count). */
export const activeCount = (f) => LIST_KEYS.reduce((n, k) => n + (f[k].length ? 1 : 0), 0) + (f.q ? 1 : 0);

/** Toggle `value` in list filter `key`, returning new filters. */
export function toggleValue(filters, key, value) {
  const list = filters[key].includes(value) ? filters[key].filter((v) => v !== value) : [...filters[key], value];
  return { ...filters, [key]: list };
}

const ciIncludes = (hay, needle) => hay.toLowerCase().includes(needle.toLowerCase());

/**
 * Does `issue` (as returned by the API) still belong in a list with these filters?
 * Used to place live updates without refetching the whole list. Text search
 * also matches descriptions on the server, which slim list items lack, so an
 * issue already in a text-filtered list is kept (`present`).
 * @param {any} issue @param {Filters} f @param {{ me?: string, present?: boolean }} [ctx]
 */
export function matchesFilters(issue, f, { me, present = false } = {}) {
  if (f.status.length && !f.status.includes(issue.status?.id)) return false;
  if (f.category.length && !f.category.includes(issue.status?.category)) return false;
  if (f.type.length && !f.type.includes(issue.type?.id)) return false;
  if (f.label.length && !f.label.some((l) => issue.labels?.includes(l))) return false;
  if (f.assignee.length) {
    const a = issue.assignee?.id ?? null;
    const ok = f.assignee.some((v) => (v === 'unassigned' ? a === null : v === 'me' ? a !== null && a === me : a === v));
    if (!ok) return false;
  }
  if (f.q && !present) {
    const q = f.q.trim();
    if (!(ciIncludes(issue.summary ?? '', q) || ciIncludes(issue.key ?? '', q) || String(issue.number) === q)) return false;
  }
  return true;
}

/** Comparator for the list order (rank ascending; created/updated newest first). */
export function compareIssues(order) {
  if (order === 'created') return (a, b) => cmp(b.created_at, a.created_at) || cmp(b.id, a.id);
  if (order === 'updated') return (a, b) => cmp(b.updated_at, a.updated_at) || cmp(b.id, a.id);
  return (a, b) => cmp(a.rank, b.rank) || cmp(a.id, b.id);
}
const cmp = (x = '', y = '') => (x < y ? -1 : x > y ? 1 : 0);

/** Looks like an issue key (`OXI-123`)? Returns the normalised key or null. */
export function parseIssueKey(text) {
  const m = /^\s*([a-z][a-z0-9]{1,9})-(\d{1,9})\s*$/i.exec(String(text ?? ''));
  return m && Number(m[2]) > 0 ? `${m[1].toUpperCase()}-${Number(m[2])}` : null;
}
