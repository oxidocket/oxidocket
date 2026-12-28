// SPDX-License-Identifier: MPL-2.0

// Command palette search: fuzzy ranking with a boost for recently used
// commands, grouped for display.
import { rank } from './fuzzy.js';

const MAX_RESULTS = 50;
const MAX_RECENTS = 5;
const RECENT_BOOST = 4;

// Words people use for the same thing. When a command's title or keywords
// contain any entry of a group, the whole group joins its keywords, so
// "remove" finds Delete and "sign on" finds the SSO settings. Entries may be
// phrases; matching is on whole words, case-insensitively.
const SYNONYMS = [
  ['create', 'new', 'add', 'make'],
  ['delete', 'remove', 'erase'],
  ['edit', 'change', 'update', 'modify', 'rename'],
  ['settings', 'preferences', 'configure', 'configuration', 'options', 'config'],
  ['members', 'people', 'team', 'users', 'roles', 'permissions'],
  ['sign on', 'sign-on', 'signon', 'sign in', 'signin', 'sign-in', 'login', 'log in', 'sso', 'single sign-on', 'identity', 'authentication', 'auth'],
  ['sign out', 'signout', 'logout', 'log out'],
  ['statuses', 'status', 'workflow', 'transitions', 'states', 'columns'],
  ['issue', 'ticket', 'bug', 'task', 'story', 'item'],
  ['token', 'pat', 'api key', 'personal access'],
  ['theme', 'appearance', 'dark', 'light', 'mode', 'colours', 'colors'],
  ['search', 'find', 'query', 'filter', 'oql'],
  ['page', 'pages', 'document', 'doc', 'docs', 'wiki'],
  ['board', 'kanban', 'scrum'],
  ['sprint', 'iteration', 'cycle'],
  ['export', 'download', 'backup'],
  ['import', 'upload', 'migrate', 'restore'],
  ['admin', 'administration', 'administrator', 'console'],
];

const words = (text) => ` ${text.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, ' ')} `;

/** `text` plus every synonym group any of its words or phrases belong to. */
export function withSynonyms(text) {
  const have = words(text);
  const extra = SYNONYMS.filter((group) => group.some((w) => have.includes(words(w)))).flat();
  return extra.length ? `${text} ${extra.join(' ')}` : text;
}

/**
 * @param {string} query
 * @param {Array<{ id: string, title: string, group: string, keywords?: string, hint?: string, weight?: number }>} commands
 * @param {string[]} recents most recent first
 * @returns {Array<{ group: string, items: Array<{ command: any, indices: number[] }> }>}
 */
export function searchCommands(query, commands, recents) {
  if (!query.trim()) {
    const byId = new Map(commands.map((c) => [c.id, c]));
    const recent = recents.map((id) => byId.get(id)).filter(Boolean);
    const recentIds = new Set(recent.map((c) => c.id));
    const groups = new Map();
    if (recent.length) groups.set('Recent', recent);
    for (const c of commands) {
      if (recentIds.has(c.id)) continue;
      if (!groups.has(c.group)) groups.set(c.group, []);
      groups.get(c.group).push(c);
    }
    return [...groups].map(([group, cs]) => ({ group, items: cs.map((command) => ({ command, indices: [] })) }));
  }

  const ranked = rank(query, commands, (c) => c.title, (c) => withSynonyms([c.title, c.keywords, c.hint].filter(Boolean).join(' ')));
  const recency = new Map(recents.map((id, i) => [id, RECENT_BOOST * (1 - i / MAX_RECENTS)]));
  const items = ranked
    .map((r) => ({ ...r, score: r.score + (r.item.weight ?? 0) + (recency.get(r.item.id) ?? 0) }))
    .sort((a, b) => b.score - a.score || a.order - b.order)
    .slice(0, MAX_RESULTS)
    .map((r) => ({ command: r.item, indices: r.indices }));
  return items.length ? [{ group: 'Results', items }] : [];
}

export function pushRecent(recents, id) {
  return [id, ...recents.filter((r) => r !== id)].slice(0, MAX_RECENTS);
}
