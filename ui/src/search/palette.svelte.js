// The command palette's search provider: issues and projects from
// GET /search?q= as you type, your starred filters, and "search all issues".
// The palette calls `opened()` when it opens, `request(query)` as you type
// and renders `sections(query, jumpKey)`.
import { api } from '../lib/api.js';
import { quickSections } from '../lib/oql/quick.js';
import { searchHref } from '../lib/oql/url.js';
import { navigate } from '../state/nav.svelte.js';
import { openIssue } from '../issues/jump.js';
import { filterHref } from './filters.js';

const DEBOUNCE_MS = 120;
const MIN_LENGTH = 2;

const state = $state({ results: /** @type {any} */ (null), starred: /** @type {any[]} */ ([]) });
let timer = 0;
let ctrl = null;

const actions = {
  openIssue,
  openProject: (key) => navigate(`/projects/${encodeURIComponent(key)}`),
  search: (oql) => navigate(searchHref({ oql })),
};

export const paletteSearch = {
  opened() {
    state.results = null;
    api.get('/filters?scope=starred&limit=20').then(
      (page) => {
        state.starred = page.items ?? [];
      },
      () => {},
    );
  },

  /** Ask for quick results for `query` (debounced; the newest wins; 429s are skipped quietly). */
  request(query) {
    clearTimeout(timer);
    ctrl?.abort();
    const q = query.trim();
    if (q.length < MIN_LENGTH) return void (state.results = null);
    const mine = (ctrl = new AbortController());
    timer = setTimeout(async () => {
      try {
        const res = await api.get(`/search?q=${encodeURIComponent(q)}&limit=6`, { signal: mine.signal });
        if (!mine.signal.aborted) state.results = res;
      } catch {
        /* busy or offline: the palette's own commands still work */
      }
    }, DEBOUNCE_MS);
  },

  /** Starred filters (as commands), quick-search sections, and palette commands they replace. */
  sections(query, jumpKey = null) {
    const starred = state.starred.map((f) => ({
      id: `filter-${f.id}`,
      title: f.name,
      group: 'Starred filters',
      icon: 'star',
      keywords: `filter saved ${f.description} ${f.oql}`,
      subtitle: f.oql,
      run: () => navigate(filterHref(f)),
    }));
    const sections = quickSections(state.results, query, { actions, jumpKey });
    // Projects found here (best match first) replace the palette's own entries for them.
    const hide = new Set(sections.length ? state.results.projects.map((p) => `project-${p.id}`) : []);
    return { commands: starred, sections, hide };
  },
};
