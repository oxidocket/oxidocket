// SPDX-License-Identifier: MPL-2.0

// Quick search (GET /search?q=) as command-palette sections.
import { quoteIfNeeded } from './tokens.js';

/** The OQL for "search everything for these words". */
export const textQuery = (q) => `text ~ ${quoteIfNeeded(q.trim())}`;

/**
 * @param {any} results the `QuickResults` response, or null
 * @param {string} query what is typed now (results for another query are dropped)
 * @param {{ actions: { openIssue: (key: string) => void, openProject: (key: string) => void, search: (oql: string) => void },
 *           jumpKey?: string|null, known?: Set<string> }} opts `known`: ids of projects the palette lists already
 */
export function quickSections(results, query, { actions, jumpKey = null, known = new Set() }) {
  if (!results || results.query !== query.trim() || !query.trim()) return [];
  const item = (command) => ({ command: { transient: true, ...command }, indices: [] });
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
  const oql = textQuery(query);
  return [
    ...(issues.length ? [{ group: 'Matching issues', items: issues }] : []),
    ...(projects.length ? [{ group: 'Matching projects', items: projects }] : []),
    { group: EVERYWHERE, items: [item({ id: 'quick-open-search', title: `Search all issues for “${query.trim()}”`, subtitle: oql, icon: 'search', run: () => actions.search(oql) })] },
  ];
}

const EVERYWHERE = 'Search everywhere';

/** Does the palette query look like an API endpoint (`GET …`, `post`, `/issues`)? */
export const looksLikeEndpoint = (q) => /^\s*(\/|(get|post|put|patch|delete)\b)/i.test(q);

/**
 * The palette's sections: the typed issue key, then commands (so Enter keeps
 * running the best command while results arrive), then issues and projects
 * found, then API endpoints (unless the query names one: they are among the
 * commands then), and the full search last.
 */
export function paletteOrder({ jump, commands, quick, api = [] }) {
  const found = quick.filter((s) => s.group !== EVERYWHERE);
  const everywhere = quick.filter((s) => s.group === EVERYWHERE);
  return [...(jump ? [jump] : []), ...commands, ...found, ...api, ...everywhere];
}
