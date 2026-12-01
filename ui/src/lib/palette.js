// Command palette search: fuzzy ranking with a boost for recently used
// commands, grouped for display.
import { rank } from './fuzzy.js';

const MAX_RESULTS = 50;
const MAX_RECENTS = 5;
const RECENT_BOOST = 4;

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

  const ranked = rank(query, commands, (c) => c.title, (c) => [c.keywords, c.hint].filter(Boolean).join(' '));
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
