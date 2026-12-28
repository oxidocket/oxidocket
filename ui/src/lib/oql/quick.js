// SPDX-License-Identifier: MPL-2.0

// Quick search (GET /search?q=) as command-palette sections.
import { matchIndices, snippetParts } from '../matches.js';
import { stripBidi } from '../text.js';
import { quoteIfNeeded } from './tokens.js';

/** The OQL for "search everything for these words". */
export const textQuery = (q) => `text ~ ${quoteIfNeeded(q.trim())}`;

/**
 * @param {any} results the `QuickResults` response, or null
 * @param {string} query what is typed now (results for another query are dropped)
 * @param {{ actions: { openIssue: (key: string) => void, openProject: (key: string) => void, openPage?: (path: string) => void, search: (oql: string) => void },
 *           jumpKey?: string|null, known?: Set<string>, knownPages?: Set<string>, place?: (card: any) => string }} opts
 *   `known` and `knownPages`: ids of the projects and pages the palette lists already; `place`: where a page is, in words
 */
export function quickSections(results, query, { actions, jumpKey = null, known = new Set(), knownPages = new Set(), place = () => '' }) {
  if (!results || results.query !== query.trim() || !query.trim()) return [];
  const item = ({ title, ...command }) => {
    const clean = stripBidi(title);
    return { command: { transient: true, title: clean, ...command }, indices: matchIndices(clean, query) };
  };
  const issues = results.issues
    .filter((h) => h.issue.key !== jumpKey)
    .map((h) =>
      item({
        id: `quick-issue-${h.issue.id}`,
        title: h.issue.summary,
        subtitle: h.matched === 'description' ? `${h.issue.status?.name ?? ''}, found in the description` : h.issue.status?.name,
        hint: h.issue.key,
        icon: 'ticket',
        run: () => actions.openIssue(h.issue.key),
      }),
    );
  const projects = results.projects.filter((p) => !known.has(p.id)).map((p) =>
    item({ id: `quick-project-${p.id}`, title: p.name, hint: p.key, icon: 'projects', subtitle: p.is_archived ? 'Archived' : undefined, run: () => actions.openProject(p.key) }),
  );
  const pages = (results.pages ?? []).filter((h) => !knownPages.has(h.page.id)).map((h) =>
    item({ id: `quick-page-${h.page.id}`, title: h.page.title, subtitle: place(h.page), snippet: snippetParts(h.snippet, query), icon: 'page', run: () => actions.openPage(h.page.path) }),
  );
  const oql = textQuery(query);
  return [
    ...(issues.length ? [{ group: 'Matching issues', items: issues }] : []),
    ...(projects.length ? [{ group: 'Matching projects', items: projects }] : []),
    ...(pages.length ? [{ group: 'Matching pages', items: pages }] : []),
    { group: EVERYWHERE, items: [{ ...item({ id: 'quick-open-search', title: `Search all issues for “${query.trim()}”`, subtitle: oql, icon: 'search', run: () => actions.search(oql) }), indices: [] }] },
  ];
}

const EVERYWHERE = 'Search everywhere';

/** Does the palette query look like an API endpoint (`GET …`, `post`, `/issues`)? */
export const looksLikeEndpoint = (q) => /^\s*(\/|(get|post|put|patch|delete)\b)/i.test(q);

/**
 * The palette's sections: the typed issue key, then commands (so Enter keeps
 * running the best command while results arrive), then issues, projects
 * and pages found, then API endpoints (unless the query names one: they are among the
 * commands then), and the full search last. What you viewed last comes after the
 * first group: it arrives late, and Enter must not change under your hand.
 */
export function paletteOrder({ jump, commands, quick, api = [], viewed = [] }) {
  const found = quick.filter((s) => s.group !== EVERYWHERE);
  const everywhere = quick.filter((s) => s.group === EVERYWHERE);
  return [...(jump ? [jump] : []), ...commands.slice(0, 1), ...viewed, ...commands.slice(1), ...found, ...api, ...everywhere];
}
