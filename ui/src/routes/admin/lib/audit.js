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

const TYPE_NAMES = {
  board: 'Board',
  sprint: 'Sprint',
  saved_filter: 'Filter',
  api_token: 'API token',
  auth_provider: 'Sign-in provider',
  issue: 'Issue',
  comment: 'Comment on',
  issue_type: 'Issue type',
  workflow: 'Status',
  session: 'Session',
  job: 'Job',
  import: 'Import',
  export: 'Export',
};

// Kinds the server resolves names for (mirrors TARGET_NAMES in audit.rs, plus people).
const NAMED = new Set(['user', 'project', 'board', 'sprint', 'saved_filter', 'api_token', 'auth_provider', 'issue', 'comment', 'issue_type', 'workflow']);

/**
 * The target chip's text: the server-resolved name (prefixed with its kind,
 * except for people and projects, whose names say what they are), or for a
 * target that no longer exists its kind and a short id.
 */
export function targetLabel(e) {
  if (e.target_type === 'instance') return 'Instance settings';
  const kind = TYPE_NAMES[e.target_type];
  if (e.target_name) return kind && e.target_type !== 'project' ? `${kind}: ${e.target_name}` : e.target_name;
  const id = e.target_id.length > 12 ? e.target_id.slice(0, 8) : e.target_id;
  const what = kind ?? e.target_type.replace(/_/g, ' ');
  // Only named kinds lose their name by being deleted; the rest never have one.
  return NAMED.has(e.target_type) ? `Deleted ${what.toLowerCase()} ${id}` : `${what} ${id}`;
}

/** The actor's name for display: a user, or who acted when no user did. */
export function actorName(entry) {
  if (entry.actor) return entry.actor.display_name || entry.actor.username;
  return entry.actor_id ? 'A deleted user' : 'Someone signed out';
}
