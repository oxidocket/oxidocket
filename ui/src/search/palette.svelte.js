// SPDX-License-Identifier: MPL-2.0

// The command palette's search provider: issues, projects and pages from
// GET /search?q= as you type, what you viewed last, your starred filters, and
// "search all issues". The palette calls `opened()` when it opens,
// `request(query)` as you type and renders `sections(query)`.
import { api } from '../lib/api.js';
import { quickSections } from '../lib/oql/quick.js';
import { searchHref } from '../lib/oql/url.js';
import { samePath } from '../lib/pages/paths.js';
import { stripBidi } from '../lib/text.js';
import { navigate } from '../state/nav.svelte.js';
import { openIssue } from '../issues/jump.js';
import { placeOf, titleOf } from '../pages/cards.js';
import { filterHref } from './filters.js';
import { projects } from '../state/projects.svelte.js';
import { Lookup } from './lookup.svelte.js';
import { loadViewed } from './recent.js';

const DEBOUNCE_MS = 120;
const MIN_LENGTH = 2;
const VIEWED = 5;

// Apart, so that a slow search of the pages' texts never delays the tickets.
const search = (more) => (query) => api.get(`/search?q=${encodeURIComponent(query)}&limit=6${more}`);
const tickets = new Lookup(search(''));
const pages = new Lookup(search('&kinds=pages'));
const state = $state({ /** @type {any[]} */ starred: [], /** @type {any[]} */ viewed: [] });
let timer = 0;
/** Counts sign-outs: what was asked before is nobody's any more. */
let person = 0;

const actions = {
  openIssue,
  openProject: (key) => navigate(`/projects/${encodeURIComponent(key)}`),
  openPage: (path) => navigate(path),
  search: (oql) => navigate(searchHref({ oql })),
};

const starredCommand = (f) => ({
  id: `filter-${f.id}`,
  title: f.name,
  group: 'Starred filters',
  icon: 'star',
  keywords: `filter saved ${f.description} ${f.oql}`,
  subtitle: f.oql,
  run: () => navigate(filterHref(f)),
});

const viewedCommand = ({ issue, page }) =>
  page
    ? { id: `viewed-${page.id}`, title: titleOf(page), subtitle: placeOf(page), icon: 'page', transient: true, run: () => actions.openPage(page.path) }
    : { id: `viewed-${issue.id}`, title: stripBidi(issue.summary), subtitle: issue.status?.name, hint: issue.key, icon: 'ticket', transient: true, run: () => openIssue(issue.key) };

/** What is on the screen already is no place to go to. */
const isHere = ({ issue, page }) => samePath(location.pathname, page ? page.path : `/issues/${issue.key}`);

export const paletteSearch = {
  opened() {
    const mine = person;
    const keep = (name) => (items) => mine === person && (state[name] = items);
    api.get('/filters?scope=starred&limit=20').then((page) => keep('starred')(page.items ?? []), () => {});
    // One more, as one of them may be here.
    loadViewed(VIEWED + 1).then(keep('viewed'), () => {});
  },

  /** Ask for quick results for `query`, a moment after the last key. */
  request(query) {
    clearTimeout(timer);
    const q = query.trim();
    const wanted = q.length < MIN_LENGTH ? null : q;
    const ask = () => [tickets, pages].forEach((l) => l.ask(wanted));
    if (wanted === null) ask();
    else timer = setTimeout(ask, DEBOUNCE_MS);
  },

  /**
   * What is known for `query` by now.
   * @param {string} query
   * @param {{ jumpKey?: string|null, knownPages?: Set<string> }} [opts] what the palette lists already
   * @returns {{ commands: any[], viewed: any[], sections: any[], looking: boolean, note: string }}
   *   `commands`: starred filters; `looking`: more may come; `note`: what the results lack
   */
  sections(query, { jumpKey = null, knownPages } = {}) {
    const q = query.trim();
    const found = tickets.for(q);
    const read = pages.for(q);
    const viewed = q ? [] : state.viewed.filter((v) => !isHere(v)).slice(0, VIEWED);
    // Pages stand below the tickets, so they wait for them: nothing moves.
    const res = found && { issues: [], projects: [], ...found.res, query: q, pages: read?.res?.pages ?? [] };
    return {
      commands: state.starred.map(starredCommand),
      viewed: viewed.length ? [{ group: 'Recently viewed', items: viewed.map((v) => ({ command: viewedCommand(v), indices: [] })) }] : [],
      // Your projects are palette commands already; list only the others found.
      sections: quickSections(res, query, { actions, jumpKey, known: new Set(projects.items.map((p) => p.id)), knownPages, place: placeOf }),
      looking: q.length >= MIN_LENGTH && !(found && read),
      note: noteFor(found, read),
    };
  },

  /** Someone else may use this tab next. */
  reset() {
    person++;
    clearTimeout(timer);
    tickets.reset();
    pages.reset();
    Object.assign(state, { starred: [], viewed: [] });
  },
};

function noteFor(found, read) {
  const [noIssues, noPages] = [found && !found.res, read && !read.res];
  if (noIssues || noPages) return `${noIssues && noPages ? 'Issues and pages' : noIssues ? 'Issues' : 'Pages'} could not be searched just now. Type on to try again.`;
  return read?.res?.pages_incomplete ? 'There may be more pages. Another word helps to find them.' : '';
}
