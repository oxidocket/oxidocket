// SPDX-License-Identifier: MPL-2.0

// Console filters live in the URL: shareable, bookmarkable and kept across
// reloads. A schema describes each filter once; these pure functions convert
// between the URL query, the filter object and the API's query parameters.
//
//   { q: { type: 'text' },
//     status: { type: 'enum', values: ['all', 'active'], default: 'all', api: (v) => ['is_active', v === 'active'] },
//     from: { type: 'date' } }   // YYYY-MM-DD in the URL, RFC 3339 for the API
//
// `api(value)` may rename or translate a value: return [name, value], or null
// to leave it out. Without it, dates map to day boundaries in local time
// (`to` is exclusive, so it becomes the next midnight) and text passes through.

/** @typedef {{ type: 'text'|'enum'|'date', values?: string[], default?: string, api?: (v: string) => [string, any] | null }} FilterDef */
/** @typedef {Record<string, FilterDef>} FilterSchema */

const DAY = /^(\d{4})-(\d{2})-(\d{2})$/;

function validDay(v) {
  const m = DAY.exec(v ?? '');
  if (!m) return false;
  const d = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
  return d.getMonth() === Number(m[2]) - 1 && d.getDate() === Number(m[3]);
}

const fallback = (def) => def.default ?? '';

/** @param {Record<string,string>} query @param {FilterSchema} schema */
export function parseFilters(query = {}, schema) {
  const out = {};
  for (const [key, def] of Object.entries(schema)) {
    const raw = String(query[key] ?? '').trim();
    if (def.type === 'enum') out[key] = def.values?.includes(raw) ? raw : fallback(def);
    else if (def.type === 'date') out[key] = validDay(raw) ? raw : fallback(def);
    else out[key] = raw || fallback(def);
  }
  return out;
}

/** The URL query for `filters`: only values that differ from their default. */
export function filtersToQuery(filters, schema) {
  const out = {};
  for (const [key, def] of Object.entries(schema)) {
    const v = String(filters[key] ?? '').trim();
    if (v && v !== fallback(def)) out[key] = v;
  }
  return out;
}

export const isFiltered = (filters, schema) => Object.keys(filtersToQuery(filters, schema)).length > 0;

/** `path?query` for `filters`, plus `extra` parameters (e.g. an open drawer). */
export function filtersHref(path, filters, schema, extra = {}) {
  const params = new URLSearchParams(filtersToQuery(filters, schema));
  for (const [k, v] of Object.entries(extra)) if (v != null && v !== '') params.set(k, String(v));
  const qs = params.toString();
  return qs ? `${path}?${qs}` : path;
}

function day(v, offset) {
  if (!validDay(v)) return null;
  const [, y, m, d] = DAY.exec(v).map(Number);
  return new Date(y, m - 1, d + offset).toISOString();
}
/** Local midnight at the start of a YYYY-MM-DD day, as RFC 3339. */
export const dayStart = (v) => day(v, 0);
/** Local midnight after a YYYY-MM-DD day: an exclusive upper bound. */
export const dayEndExclusive = (v) => day(v, 1);

/** API query parameters for `filters`. */
export function apiParams(filters, schema) {
  const params = new URLSearchParams();
  for (const [key, def] of Object.entries(schema)) {
    const v = filters[key];
    if (v == null || v === '' || (def.type === 'enum' && v === fallback(def))) continue;
    let pair;
    if (def.api) pair = def.api(v);
    else if (def.type === 'date') pair = [key, key === 'to' ? dayEndExclusive(v) : dayStart(v)];
    else pair = [key, v];
    if (pair && pair[1] != null && pair[1] !== '') params.set(pair[0], String(pair[1]));
  }
  return params;
}
