// Audit log filters and exports.
import { BASE } from '../../../lib/api.js';
import { apiParams } from './filters.js';

export const AUDIT_FILTERS = {
  actor: { type: 'text' },
  action: { type: 'text' },
  target_type: { type: 'text' },
  target_id: { type: 'text' },
  from: { type: 'date' },
  to: { type: 'date' },
};

/**
 * Options for the action filter from `/admin/audit/facets`: each family
 * (`user.`) first, as a prefix that matches all of its actions, then the
 * actions themselves, most frequent first. The current value is kept even if
 * the facets don't list it (a hand-edited URL).
 */
export function actionOptions(facets = [], current = '') {
  const families = new Map();
  for (const f of facets) {
    const family = f.value.includes('.') ? `${f.value.split('.')[0]}.` : f.value;
    if (!families.has(family)) families.set(family, []);
    families.get(family).push(f);
  }
  const out = [{ value: '', label: 'Any action' }];
  for (const [family, actions] of [...families].sort(([a], [b]) => a.localeCompare(b))) {
    const total = actions.reduce((n, a) => n + a.count, 0);
    if (family.endsWith('.')) out.push({ value: family, label: `${family}* (${total})` });
    for (const a of actions) if (a.value !== family) out.push({ value: a.value, label: ` ${a.value} (${a.count})` });
  }
  if (current && !out.some((o) => o.value === current)) out.push({ value: current, label: current });
  return out;
}

/** The export download URL for the same filters as the list. */
export function exportHref(filters, format) {
  const p = apiParams(filters, AUDIT_FILTERS);
  p.set('format', format);
  return `${BASE}/admin/audit/export?${p}`;
}

/** The actor's name for display: a user, or who acted when no user did. */
export function actorName(entry) {
  if (entry.actor) return entry.actor.display_name || entry.actor.username;
  return entry.actor_id ? 'A deleted user' : 'Someone signed out';
}
