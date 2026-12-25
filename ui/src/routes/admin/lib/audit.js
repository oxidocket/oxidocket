// SPDX-License-Identifier: MPL-2.0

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
  auth_provider: 'Sign-on provider',
  issue: 'Issue',
  comment: 'Comment on',
  issue_type: 'Issue type',
  page: 'Page',
  workflow: 'Status',
  session: 'Session',
  invitation: 'Invitation',
  job: 'Job',
  import: 'Import',
  export: 'Export',
};

// Kinds the server resolves names for (mirrors TARGET_NAMES in audit.rs, plus people).
const NAMED = new Set(['user', 'project', 'board', 'sprint', 'saved_filter', 'api_token', 'auth_provider', 'issue', 'comment', 'page', 'issue_type', 'workflow']);

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
// "API token" keeps its capitals mid-sentence; other kinds go lower case.
const midSentence = (kind) => (/^[A-Z]{2}/.test(kind) ? kind : kind.charAt(0).toLowerCase() + kind.slice(1));

// One-of-a-kind targets: [chip, as a sentence's object].
const SINGLETONS = { instance: ['Instance settings', 'the instance settings'], audit_log: ['Audit log', 'the audit log'], email_settings: ['Email settings', 'the email settings'] };

/** A target type as a noun mid-sentence ("status", "API token", "account"). */
function noun(type) {
  const own = { user: 'account', project: 'project', comment: 'comment' }[type];
  return own ?? midSentence(TYPE_NAMES[type] ?? type.replace(/_/g, ' '));
}

/** “name”, with quotes inside turned single (as the server's sentences do). */
const quoted = (name) => `“${String(name).replace(/“/g, '‘').replace(/”/g, '’')}”`;

/**
 * The target chip's text: the name at the time (prefixed with its kind,
 * except for people and projects, whose names say what they are) and its
 * name now if renamed since; without a name, its kind and the end of its id
 * (a UUIDv7 starts with its creation time, so the end tells items apart).
 */
export function targetLabel(e) {
  if (SINGLETONS[e.target_type]) return SINGLETONS[e.target_type][0];
  // Workflow edits target the project (its id), not one status.
  if (e.action === 'workflow.updated') return e.project_key ? `Workflow of ${e.project_key}` : 'Workflow';
  const kind = TYPE_NAMES[e.target_type];
  if (e.target_name) {
    const name = kind && e.target_type !== 'project' ? `${kind}: ${e.target_name}` : e.target_name;
    return e.target_current_name ? `${name} (now ${quoted(e.target_current_name)})` : name;
  }
  const what = kind ?? e.target_type.replace(/_/g, ' ');
  if (!UUID.test(e.target_id)) return e.target_type === 'user' ? 'Unknown account' : `${what} ${e.target_id}`;
  const id = e.target_id.slice(-8);
  // Only named kinds lose their name by being deleted; the rest never have one.
  return NAMED.has(e.target_type) ? `Deleted ${midSentence(what)} ${id}` : `${what} ${id}`;
}

/** The target chip's tooltip: what clicking it filters by, with the full id. */
export function targetTitle(e) {
  if (SINGLETONS[e.target_type]) return `Show everything about ${SINGLETONS[e.target_type][1]}`;
  const id = UUID.test(e.target_id) ? ` (id ${e.target_id})` : '';
  return `Show everything about this ${noun(e.target_type)}${id}`;
}

/** The actor's name for display: a user, or who acted when no user did. */
export function actorName(entry) {
  if (entry.actor) return entry.actor.display_name || entry.actor.username;
  if (entry.data?.via === 'master_key') return 'The master admin API key';
  return entry.actor_id ? 'A deleted user' : 'Someone signed out';
}
