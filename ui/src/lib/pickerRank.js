// SPDX-License-Identifier: MPL-2.0

// Ordering for picker options as you type: what you typed exactly wins,
// then labels that start with it, then labels with a word that starts with
// it, then fuzzy matches. So "high" picks High (not Highest) and "prog"
// picks In Progress.
import { rank } from './fuzzy.js';

/**
 * @template {{ label: string, keywords?: string, hint?: string }} T
 * @param {string} query @param {T[]} items @returns {T[]}
 */
export function rankOptions(query, items) {
  const q = query.trim().toLowerCase();
  if (!q) return items;
  const tier = (item) => {
    const label = item.label.toLowerCase();
    if (label === q) return 0;
    if (label.startsWith(q)) return 1;
    if (label.split(/[\s\-_/]+/).some((w) => w.startsWith(q))) return 2;
    return 3;
  };
  const fuzzy = rank(q, items, (i) => i.label, (i) => [i.keywords, i.hint].filter(Boolean).join(' '));
  return fuzzy
    .map((r) => ({ item: r.item, tier: tier(r.item), score: r.score, order: r.order }))
    .sort((a, b) => a.tier - b.tier || (a.tier < 3 ? a.item.label.length - b.item.label.length || a.order - b.order : b.score - a.score || a.order - b.order))
    .map((r) => r.item);
}
