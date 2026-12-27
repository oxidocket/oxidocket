// SPDX-License-Identifier: MPL-2.0

// How an import plan (the dry run of `POST /projects/import`,
// `/admin/import`, `/projects/import/jira`) is presented: counts, located
// errors, warnings by risk, the settings diff, what happens to people, the
// decisions a reviewer can make, and the options those decisions send.
// Pure functions, tested in plan.test.js.

import { formatCount } from '../format.js';
import { plainText } from '../markdownText.js';
import { describeSetting, settingLabel } from '../../routes/admin/lib/settingsForm.js';

const ORDER = [
  'projects',
  'members',
  'issue_types',
  'statuses',
  'transitions',
  'issues',
  'comments',
  'links',
  'history',
  'watchers',
  'pages',
  'page_versions',
  'attachments',
  'boards',
  'board_columns',
  'board_ranks',
  'sprints',
  'sprint_issues',
  'saved_filters',
  'filter_stars',
  'users',
  'providers',
  'settings',
];
const LABELS = {
  issue_types: 'Issue types',
  history: 'History entries',
  page_versions: 'Versions of pages',
  attachments: 'Files',
  board_columns: 'Board columns',
  board_ranks: 'Card positions',
  sprint_issues: 'Sprint issues',
  saved_filters: 'Saved filters',
  filter_stars: 'Filter stars',
  users: 'People',
  providers: 'Sign-on providers',
  settings: 'Instance settings',
};
// Pieces of files and of sealed personal spaces: their number means nothing to a person.
const PIECES = new Set(['attachment_data', 'sealed_spaces', 'spaces']);
const humanize = (key) => {
  const s = String(key).replaceAll('_', ' ');
  return s.charAt(0).toUpperCase() + s.slice(1);
};

/** Records per type, in a reading order, without zeros. */
export function countRows(counts = {}) {
  const rank = (k) => (ORDER.includes(k) ? ORDER.indexOf(k) : ORDER.length);
  return Object.entries(counts)
    .filter(([k, n]) => n > 0 && !PIECES.has(k))
    .sort(([a], [b]) => rank(a) - rank(b) || a.localeCompare(b))
    .map(([key, count]) => ({ key, label: LABELS[key] ?? humanize(key), count }));
}

/** Where a finding is: "issues.ndjson, line 17 · OXI-17 · summary". */
export function locate(f) {
  const place = f.file ? `${f.file}${f.line != null ? `, line ${f.line}` : ''}` : '';
  return [place, f.record, f.field].filter(Boolean).join(' · ');
}

// Errors the review itself can fix: a new project key, or mapping a person.
// (An invalid user, e.g. a placeholder whose username is taken here, is
// fixed by mapping them to an existing account.)
const FIX = { key_taken: 'key', invalid_key: 'key', matches_admin: 'mapping', needs_review: 'mapping', invalid_user: 'mapping' };

/**
 * Errors by file (general ones first), in line order, each with what fixes
 * it in the review. `except`: fixes shown elsewhere (e.g. 'key', inline).
 */
export function groupErrors(errors = [], { except = [] } = {}) {
  const groups = new Map();
  for (const f of errors) {
    if (except.includes(FIX[f.code])) continue;
    const k = f.file ?? null;
    if (!groups.has(k)) groups.set(k, []);
    groups.get(k).push({ ...f, fix: FIX[f.code] ?? null, where: locate(f) });
  }
  return [...groups.entries()]
    .sort(([a], [b]) => (a === null ? -1 : b === null ? 1 : a.localeCompare(b)))
    .map(([file, items]) => ({ file, items: items.sort((x, y) => (x.line ?? 0) - (y.line ?? 0)) }));
}

// What each warning risks if applied without a look.
const HIGH = new Set(['email_differs', 'provider_review', 'creates_administrators', 'creates_password_logins', 'signup_open', 'unsafe_previews_on', 'matches_admin', 'space_other_key']);
const MEDIUM = new Set(['matched_by_username', 'replaces_settings', 'provider_disabled', 'creates_sso_logins', 'local_login_kept', 'long_sessions', 'maintenance_on', 'tokens_over_maximum', 'banner', 'provider_skipped', 'too_many_attachments', 'space_owner_differs', 'space_account_differs', 'space_owner_has_one', 'space_owner_inactive', 'space_unshared']);
const LEVELS = [
  { level: 'high', title: 'Review before applying' },
  { level: 'medium', title: 'Worth checking' },
  { level: 'info', title: 'For your information' },
];
export const riskOf = (code) => (HIGH.has(code) ? 'high' : MEDIUM.has(code) ? 'medium' : 'info');

/** Warnings by risk, the dangerous ones first (empty groups left out). */
export function groupWarnings(warnings = []) {
  return LEVELS.map((l) => ({ ...l, items: warnings.filter((w) => riskOf(w.code) === l.level).map((w) => ({ ...w, where: locate(w) })) })).filter((g) => g.items.length);
}

/** The personal spaces of an archive, in a sentence (`''`: it has none). */
export function spacesText(spaces = []) {
  if (!spaces.length) return '';
  const come = spaces.filter((s) => s.imported).length;
  const count = (n) => `${formatCount(n)} personal space${n === 1 ? '' : 's'}`;
  if (come === spaces.length) return `${count(come)} will be imported.`;
  return `${formatCount(come)} of ${count(spaces.length)} will be imported. The notes say why the others are left out.`;
}

const isPlain = (v) => v !== null && typeof v === 'object' && !Array.isArray(v);
const show = (v) => (v == null || (Array.isArray(v) && !v.length) ? 'none' : typeof v === 'string' ? v : Array.isArray(v) ? v.join(', ') : JSON.stringify(v));
const RISKY_SETTINGS = /^(banner|signup|maintenance|session_ttl_hours|max_token_lifetime_days|office_previews_enabled|unsafe_previews_enabled)/;

/** The instance settings an import changes, as before → after rows (nested settings flattened). */
export function settingsRows(changes = {}) {
  const rows = [];
  const walk = (path, before, after) => {
    // An object on either side (the other may be unset): compare field by field.
    if ((isPlain(before) || before == null) && (isPlain(after) || after == null) && (isPlain(before) || isPlain(after))) {
      const b = before ?? {};
      const a = after ?? {};
      for (const k of new Set([...Object.keys(b), ...Object.keys(a)])) {
        if (JSON.stringify(b[k] ?? null) !== JSON.stringify(a[k] ?? null)) walk([...path, k], b[k], a[k]);
      }
      return;
    }
    const key = path.join('.');
    const parent = path.length > 1 ? changes[path[0]] : null;
    // In the admin settings' words where known ('Who can sign up: Open to anyone').
    const say = (v, side) => plainText(describeSetting(key, v, !parent || parent[side] != null) ?? show(v));
    const [was, will] = [say(before, 'before'), say(after, 'after')];
    if (was === will) return; // e.g. unset vs an empty list
    const label = settingLabel(key) ?? [humanize(path[0]), ...path.slice(1).map((p) => p.replaceAll('_', ' '))].join(' › ');
    rows.push({ key, label, before: was, after: will, risky: RISKY_SETTINGS.test(key) });
  };
  for (const [k, { before, after }] of Object.entries(changes)) walk([k], before, after);
  return rows.sort((a, b) => a.key.localeCompare(b.key));
}

const ACTIONS = [
  ['match', 'Matched to existing accounts'],
  ['create_placeholder', 'New inactive placeholders'],
  ['create_account', 'Accounts restored'],
  ['needs_review', 'Need a decision'],
];

/** What happens to the people in the archive, by action (with restored administrators counted). */
export function userSummary(users = []) {
  return ACTIONS.map(([action, label]) => {
    const of = users.filter((u) => u.action === action);
    const admins = of.filter((u) => u.is_admin).length;
    return { action, label, count: of.length, ...(action === 'create_account' && admins ? { admins } : {}) };
  }).filter((r) => r.count);
}

/**
 * The decisions the reviewer can make: project keys (taken or invalid ones
 * explained), the people to decide on, and every person matched to an
 * account here (each can be overridden). Which section a person is in comes
 * from `base` (the plan as uploaded), so it does not move while choices are
 * dry-run; their details come from `plan` (the latest dry run).
 *
 * `owner`: whose the space is that comes by itself (`scope` "space"), apart
 * from the others, because this choice decides who gets it. It is made also
 * when the importer would create an account (`isNew`), but not when their own
 * account is here (`isFixed`): then the server gives it to nobody else.
 */
export function decisions(plan, mapping = {}, { base = plan } = {}) {
  const errors = plan.errors ?? [];
  const keyError = (p) => errors.find((e) => FIX[e.code] === 'key' && (e.record === p.archive_key || e.record === p.key));
  const keyText = (p, e) => (e.code === 'key_taken' ? `${p.key} is taken here: choose a new key for the copy.` : `“${p.key}” is not a valid key: 2 to 10 characters, an uppercase letter first, then uppercase letters or digits.`);
  const flags = (p) => new Map((p.errors ?? []).filter((e) => FIX[e.code] === 'mapping').map((e) => [e.record, e]));
  const baseFlags = flags(base);
  const nowFlags = flags(plan);
  const baseUsers = new Map((base.users ?? []).map((u) => [u.archive_id, u]));
  const people = [];
  const matched = [];
  let owner = null;
  const users = plan.users ?? [];
  const lone = ownerIn(base);
  // An account that was chosen can be gone since: then the server leaves its person out.
  const gone = lone && !users.some((u) => u.archive_id === lone.archive_id) ? [lone] : [];
  for (const u of [...users, ...gone]) {
    const b = baseUsers.get(u.archive_id) ?? u;
    const isOwner = u.archive_id === lone?.archive_id;
    const isNew = b.action.startsWith('create');
    const isMatched = b.action === 'match' && !baseFlags.has(b.username);
    const flag = nowFlags.get(u.username);
    if (!isOwner && !isMatched && !baseFlags.has(b.username) && !flag && !mapping[u.archive_id]) continue;
    const email = u.email ?? null;
    const localEmail = b.local_email ?? null;
    const person = {
      archiveId: u.archive_id,
      username: u.username,
      name: u.display_name,
      email,
      reason: flag?.code ?? (isMatched ? 'matched' : isOwner && isNew ? 'new' : 'chosen'),
      // The server's sentence, without its "users.ndjson (name): " prefix.
      message: (flag?.message ?? '').replace(/^users\.ndjson \([^)]*\): /, ''),
      localId: b.local_id,
      localUsername: b.local_username,
      localEmail,
      matchedBy: b.matched_by ?? null,
      emailDiffers: !!(email && localEmail && email.toLowerCase() !== localEmail.toLowerCase()),
      isNew,
      isOwner,
      isFixed: isOwner && b.matched_by === 'id',
    };
    if (isOwner) owner = person;
    else (isMatched ? matched : people).push(person);
  }
  return {
    keys: (plan.projects ?? []).map((p) => {
      const e = keyError(p);
      return { archiveKey: p.archive_key, key: p.key, error: e ? keyText(p, e) : null };
    }),
    people,
    matched,
    owner,
  };
}

/** The person in the archive whose space comes by itself. */
const ownerIn = (plan) => (plan?.scope === 'space' && plan.users?.find((u) => u.username === plan.spaces?.[0]?.owner)) || null;

/** What to do in the review when the space cannot go to `owner` (of `decisions`); `''`: nothing there. */
export function ownerFix(code, owner) {
  if (!owner) return '';
  if (code === 'space_owner_differs') return 'Decide under People above.';
  if (code !== 'space_owner_has_one') return '';
  return owner.isFixed ? 'Nobody can have two, and this one can only go back to its owner.' : 'Nobody can have two. Under People above, choose another account or a new one.';
}

/** The account here that got the space that came by itself, or null. `accounts`: those picked in the review. */
export function spaceOwner(plan, result, accounts = {}) {
  const u = result?.spaces ? ownerIn(plan) : null;
  const id = u && result.user_map?.[u.archive_id];
  if (!id) return null;
  const created = result.users_created?.find((c) => c.id === id);
  const username = created?.username ?? accounts[u.archive_id]?.username ?? (u.local_id === id ? u.local_username : '');
  return { id, username, isNew: !!created };
}

const MATCHED_BY = { id: 'account id', external_id: 'sign-on identity', email: 'email', username: 'username', override: 'your choice' };
/** How a person was matched, in words. */
export const matchedByText = (how) => MATCHED_BY[how] ?? how ?? '';

/**
 * Matched people whose email differs from the account they are matched to
 * (a likely different person), as review notes. People the server already
 * asks about are decided under People instead.
 */
export function emailWarnings(matched = []) {
  return matched
    .filter((p) => p.emailDiffers && p.reason === 'matched')
    .map((p) => ({
      code: 'email_differs',
      record: p.username,
      message: `${p.name} (${p.email}) is matched by ${matchedByText(p.matchedBy)} to the account ${p.localUsername} here, whose email is ${p.localEmail}. Choose under People whether this is the same person.`,
    }));
}

const sentence = (t) => {
  const s = t.trim();
  const c = s.charAt(0).toUpperCase() + s.slice(1);
  return /[.!?]$/.test(c) ? c : `${c}.`;
};

/**
 * A server finding in plain words: what to do in the review, not which API option to send.
 * `done`: after the import, when nothing can be decided there any more.
 */
export function plainMessage(text = '', { done = false } = {}) {
  return sentence(
    plainText(text)
      .replace(/^users\.ndjson \([^)]*\): /, '')
      .replace(/[:;] (confirm with|map this user explicitly with) user_mapping \([^)]*\)/, ': choose whether this is the same person')
      .replace(/Map the owner to "create" with user_mapping(, or let)?/, (_, or) => (done && or ? 'Let' : `Under People, create an account for the owner${or ?? ''}`))
      .replace(/, or map its owner to an existing account with user_mapping$/, done ? '' : ', or choose an existing account for its owner under People')
      .replace(/; check it, or map this user with user_mapping$/, done ? '' : '. Check it under People')
      .replace(/ \(option [^)]*\)/g, '')
      .replace(/ \(or pass "retry": true\)/, ''),
  );
}

// Markdown (banner text, server messages) as plain words: shared with the palette.
export { plainText };

/** What happens to a project's issue keys and ids. */
export const idsText = (preserved) => (preserved ? 'Issue keys kept' : 'Copied with new keys');

/**
 * A review's choices: new project keys, people mapped (archive id → local
 * id or "create"), the accounts picked for them (to show who, also after a
 * reload, without looking them up; never sent), and the name and colour of
 * projects imported under a new key (archive key → {name, color}; sent as
 * `project_details`, so the import sets them).
 */
export const freshChoices = () => ({ keys: {}, mapping: {}, accounts: {}, copies: {} });

/** What a dry run depends on: choices with the same key need no new one. */
export const checkedKey = ({ keys = {}, mapping = {}, copies = {} }) => JSON.stringify({ keys, mapping, copies });

export const copyName = (name) => `${name} (copy)`;

/**
 * Options for a dry run or apply. `keys`: archive key → new key (blank:
 * keep); `mapping`: archive user id → local user id or "create" (blank:
 * let the importer decide). `seen`: the plan that was reviewed, to apply
 * nothing else.
 */
export function optionsFor({ keys = {}, mapping = {}, copies = {} }, projectCount, { retry = false, seen = null } = {}) {
  const out = {};
  const renamed = Object.entries(keys)
    .map(([k, v]) => [k, String(v ?? '').trim().toUpperCase()])
    .filter(([, v]) => v);
  if (renamed.length) {
    if (projectCount === 1) out.project_key = renamed[0][1];
    else out.project_keys = Object.fromEntries(renamed);
  }
  // The name and colour of a project imported under a new key.
  const details = renamed
    .map(([k]) => {
      const d = copies[k] ?? {};
      const name = String(d.name ?? '').trim();
      return [k, { ...(name ? { name } : {}), ...(d.color ? { color: d.color } : {}) }];
    })
    .filter(([, d]) => Object.keys(d).length);
  if (details.length) out.project_details = Object.fromEntries(details);
  const mapped = Object.entries(mapping).filter(([, v]) => v);
  if (mapped.length) out.user_mapping = Object.fromEntries(mapped);
  if (retry) out.retry = true;
  if (seen) out.fingerprint = seen.fingerprint;
  return out;
}

/** Can this plan be applied now; would only a retry go through; and why not. */
export function applyState(plan) {
  const n = plan.errors?.length ?? 0;
  if (plan.applied_at) return { can: false, retry: false, reason: 'This upload was already imported.' };
  if (n) return { can: false, retry: false, reason: `Fix the ${n === 1 ? '1 problem' : `${n} problems`} above first.` };
  if (!plan.ready && plan.last_failure) return { can: false, retry: true, reason: 'The last apply failed with these same choices. Change something, or retry as is.' };
  return { can: !!plan.ready, retry: false, reason: plan.ready ? '' : 'This plan is not ready.' };
}

/** The finished import, as label/value rows. */
export function resultRows(result = {}) {
  const rows = [];
  const projects = (result.projects ?? []).map((p) => (p.key && p.key !== p.archive_key ? `${p.archive_key} → ${p.key}` : p.archive_key));
  if (projects.length) rows.push({ label: 'Projects', value: projects.join(', ') });
  for (const r of countRows(result.counts).filter((r) => r.key !== 'projects' && r.key !== 'users')) rows.push({ label: r.label, value: formatCount(r.count) });
  if (result.spaces) rows.push({ label: 'Personal spaces', value: formatCount(result.spaces) });
  // Each {id, archive_id, archive_username, username}: a different username
  // means the archived one was taken here.
  const created = result.users_created;
  if (created) {
    const detail = created.map((u) => (u.username !== u.archive_username ? `${u.archive_username} → ${u.username} (renamed: ${u.archive_username} is taken here)` : u.username));
    rows.push({ label: 'Accounts created', value: formatCount(created.length), ...(detail.length ? { detail } : {}) });
  }
  if (result.ids_regenerated) {
    rows.push({ label: 'Ids regenerated', value: formatCount(result.ids_regenerated), ...(result.ids_regenerated ? { hint: 'records whose ids already existed here got new ones' } : {}) });
  }
  return rows;
}

/** Why an upload was refused, as an instruction (the wrong kind of archive points to the right choice). */
export function uploadErrorText(err, kind) {
  if (err?.status === 401) return 'Your session expired. Sign on again, then upload the file again.';
  if (err?.status === 413) return 'The file is larger than this server accepts. An administrator can raise OXIDOCKET_IMPORT_MAX_BYTES.';
  const first = err?.fieldErrors ? Object.values(err.fieldErrors).flat()[0] : null;
  const text = first ?? err?.problem?.detail ?? err?.message ?? 'The upload failed.';
  if (/\barchive of a personal space\b/i.test(text) && kind !== 'project') return 'This is the archive of a personal space. Choose “Project archive” above and upload it again.';
  if (/\bproject archive\b/i.test(text) && kind !== 'project') return 'This is a project archive. Choose “Project archive” above and upload it again.';
  if (/\binstance archive\b/i.test(text) && kind !== 'instance') return 'This is a whole-instance archive. Choose “Whole instance” above and upload it again.';
  return first ? sentence(text.replace(/: import it with [A-Z]+ \/\S+/, '')) : text;
}

const ZSTD_MAGIC = [0x28, 0xb5, 0x2f, 0xfd];

/** What the start of a file looks like: an OxiDocket archive (zstd), a Jira export (JSON or CSV text), or unknown. */
function sniff(bytes) {
  if (ZSTD_MAGIC.every((b, i) => bytes[i] === b)) return 'archive';
  // Text: no NUL or other control bytes besides tab, newline and return.
  if (bytes.some((b) => b === 0 || (b < 0x20 && b !== 9 && b !== 10 && b !== 13))) return null;
  const text = new TextDecoder().decode(bytes).replace(/^\ufeff/, '').trimStart();
  return text ? 'jira' : null;
}

/**
 * Checked before uploading (the first bytes of the file): when it is plainly
 * the other kind than the one chosen, which option to choose instead. Null
 * lets the upload go ahead (the server checks properly).
 * @param {Uint8Array} bytes
 * @param {string} kind 'project' | 'instance' | 'jira'
 */
export function sniffMismatch(bytes, kind) {
  if (!bytes?.length) return null;
  const looks = sniff(bytes);
  if (looks === 'jira' && kind !== 'jira') return 'This looks like a Jira export, not an OxiDocket archive. Choose “Jira project” above and upload it again.';
  if (looks === 'archive' && kind === 'jira') return 'This is an OxiDocket archive, not a Jira export. Choose “Project archive” or “Whole instance” above and upload it again.';
  return null;
}
