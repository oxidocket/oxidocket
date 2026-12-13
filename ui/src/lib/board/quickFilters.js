// SPDX-License-Identifier: MPL-2.0

// Quick filters narrow what a board shows without changing the board: text,
// people (`me`, `none` for unassigned, or user ids), types, priorities and
// labels. They live in the URL (`?q=&who=&type=&prio=&label=`), so a
// filtered board can be shared. Counts and WIP stay the column's true totals.

const LISTS = ['who', 'type', 'prio', 'label'];

/** @param {Record<string, any>} query */
export function parseQuick(query) {
  const list = (v) => (v ? String(v).split(',').map((s) => s.trim()).filter(Boolean) : []);
  return { text: String(query.q ?? '').trim(), ...Object.fromEntries(LISTS.map((k) => [k, list(query[k])])) };
}

/** The query with these quick filters (other keys kept, empty ones dropped). */
export function quickToQuery(quick, query = {}) {
  const out = { ...query };
  delete out.q;
  LISTS.forEach((k) => delete out[k]);
  if (quick.text) out.q = quick.text;
  for (const k of LISTS) if (quick[k].length) out[k] = quick[k].join(',');
  return out;
}

export const activeQuickFilters = (quick) => (quick.text ? 1 : 0) + LISTS.filter((k) => quick[k].length).length;

export function matchesQuick(quick, card, me) {
  if (quick.text) {
    const t = quick.text.toLowerCase();
    if (!card.summary.toLowerCase().includes(t) && !card.key.toLowerCase().includes(t)) return false;
  }
  if (quick.who.length) {
    const ok = quick.who.some((w) => (w === 'me' ? card.assignee_id === me && me != null : w === 'none' ? card.assignee_id == null : card.assignee_id === w));
    if (!ok) return false;
  }
  if (quick.type.length && !quick.type.includes(card.type_id)) return false;
  if (quick.prio.length && !quick.prio.includes(card.priority)) return false;
  if (quick.label.length && !card.labels.some((l) => quick.label.includes(l))) return false;
  return true;
}
