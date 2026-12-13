// SPDX-License-Identifier: MPL-2.0

// The search page's URL is its state: the query last run, the saved filter it
// came from, the open issue and the editor mode. Shareable and reload-proof.
import { toSearch } from '../issueFilters.js';

const KEYS = ['oql', 'filter', 'issue', 'mode'];

/** @typedef {{ oql: string, filter: string|null, issue: string|null, mode: 'advanced'|'basic' }} SearchState */

/** @param {Record<string,string>} query @returns {SearchState} */
export function parseSearchState(query = {}) {
  return {
    oql: String(query.oql ?? ''),
    filter: query.filter ? String(query.filter) : null,
    issue: query.issue ? String(query.issue).toUpperCase() : null,
    mode: query.mode === 'basic' ? 'basic' : 'advanced',
  };
}

/**
 * The URL query for `state` (only the keys given), over `base`: unrelated
 * keys of `base` stay, empty and default values are left out.
 * @param {Partial<SearchState>} state @param {Record<string,string>} [base]
 */
export function searchQuery(state, base = {}) {
  const out = { ...base };
  for (const k of KEYS) {
    if (!(k in state)) continue;
    const v = state[k];
    if (v == null || v === '' || (k === 'mode' && v === 'advanced')) delete out[k];
    else out[k] = String(v);
  }
  return out;
}

/** `/search?…` for `state`. */
export const searchHref = (state, base) => `/search${toSearch(searchQuery(state, base))}`;

/**
 * What the editor shows for `state`: the query run, else the saved filter's
 * query, else nothing. Null while the filter it needs has not loaded (keep
 * what is shown until then).
 * @param {SearchState} state @param {{ id: string, oql: string } | null} filter the loaded filter
 */
export function draftFor(state, filter) {
  if (state.oql) return state.oql;
  if (!state.filter) return '';
  return filter?.id === state.filter ? filter.oql : null;
}
