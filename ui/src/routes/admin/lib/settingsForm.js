// SPDX-License-Identifier: MPL-2.0

// The instance settings form: server document <-> form model, minimal PATCH
// bodies, the 409 conflict diff and validation errors per field. Pure, so the
// tricky parts are unit-tested (settingsForm.test.js).
//
// Rules the server imposes, which shape this module:
// * `signup` and `session_ttl_hours` are `null` to follow the environment;
//   the form models that as an explicit "source" choice and never writes the
//   effective value back.
// * Nested objects (`banner`, `signup`, `maintenance`) are replaced whole.
// * Only changed top-level keys are sent: re-sending an untouched banner or
//   maintenance window whose time has passed would fail validation.
// * `existing_tokens` is no setting but an action, required when the maximum
//   token lifetime gets shorter: `requestBody` alone adds it, so it never
//   counts as an unsaved change and never goes out on its own.

import { lifetimeText } from '../../../lib/tokenExpiry.js';

export const KEYS = ['instance_name', 'logo_url', 'default_theme', 'default_project_visibility', 'personal_spaces_enabled', 'public_access_enabled', 'banner', 'signup', 'session_ttl_hours', 'max_token_lifetime_days', 'max_attachment_mib', 'max_project_attachments_mib', 'office_previews_enabled', 'unsafe_previews_enabled', 'maintenance'];

export const KEY_LABELS = {
  instance_name: 'Instance name',
  logo_url: 'Logo',
  default_theme: 'Default theme',
  default_project_visibility: 'New project visibility',
  personal_spaces_enabled: 'Personal projects',
  public_access_enabled: 'Access without signing on',
  banner: 'Announcement banner',
  signup: 'Sign-up',
  session_ttl_hours: 'Session length',
  max_token_lifetime_days: 'Maximum API token lifetime',
  max_attachment_mib: 'Largest file',
  max_project_attachments_mib: 'Space per project',
  office_previews_enabled: 'Office previews',
  unsafe_previews_enabled: 'Previews of spreadsheets and old Office files',
  maintenance: 'Maintenance mode',
};

export const FIELD_LABELS = {
  instance_name: 'Instance name',
  logo_url: 'Logo URL',
  default_theme: 'Default theme',
  default_project_visibility: 'New project visibility',
  personal_spaces_enabled: 'Personal projects',
  public_access_enabled: 'Access without signing on',
  'banner.message': 'Message',
  'banner.severity': 'Severity',
  'banner.expires_at': 'Hide after',
  'signup.mode': 'Who can sign up',
  'signup.allowed_domains': 'Allowed domains',
  session_ttl_hours: 'Session length',
  max_token_lifetime_days: 'Maximum API token lifetime',
  max_attachment_mib: 'Largest file',
  max_project_attachments_mib: 'Space per project',
  office_previews_enabled: 'Office previews',
  unsafe_previews_enabled: 'Previews of spreadsheets and old Office files',
  'existing_tokens.action': 'Existing API tokens',
  'existing_tokens.days': 'Grace period',
  'maintenance.enabled': 'Maintenance mode',
  'maintenance.message': 'Message for users',
  'maintenance.expected_end_at': 'Expected end',
};
/** A bare nested key's errors show on its main field. */
const ALIASES = { banner: 'banner.message', signup: 'signup.mode', maintenance: 'maintenance.enabled', existing_tokens: 'existing_tokens.action' };

const pad = (n) => String(n).padStart(2, '0');

/** RFC 3339 -> `YYYY-MM-DDTHH:mm` in local time, for <input type="datetime-local">. */
export function isoToLocal(iso) {
  const d = iso ? new Date(iso) : null;
  if (!d || Number.isNaN(d.getTime())) return '';
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

/** `YYYY-MM-DDTHH:mm` (local) -> RFC 3339, or null. */
export function localToIso(local) {
  if (!local) return null;
  const d = new Date(local);
  return Number.isNaN(d.getTime()) ? null : d.toISOString();
}

export const parseDomains = (text) => String(text ?? '').split(/[\s,]+/).map((d) => d.trim()).filter(Boolean);

/** No decision yet: nothing is preselected. */
const undecided = () => ({ action: '', days: '30' });

/** The editable form model for a settings document (`GET /admin/settings`). */
export function toForm(s) {
  const eff = s.effective ?? {};
  const signup = s.signup ?? eff.signup ?? { mode: 'off', allowed_domains: [] };
  return {
    instance_name: s.instance_name ?? '',
    logo_url: s.logo_url ?? '',
    default_theme: s.default_theme ?? 'dark',
    default_project_visibility: s.default_project_visibility ?? 'private',
    personal_spaces_enabled: s.personal_spaces_enabled !== false,
    public_access_enabled: !!s.public_access_enabled,
    banner_on: !!s.banner,
    banner: { message: s.banner?.message ?? '', severity: s.banner?.severity ?? 'info', expires: isoToLocal(s.banner?.expires_at) },
    signup_source: s.signup ? 'settings' : 'environment',
    signup: { mode: signup.mode ?? 'off', domains: (signup.allowed_domains ?? []).join('\n') },
    ttl_source: s.session_ttl_hours == null ? 'environment' : 'settings',
    session_ttl_hours: String(s.session_ttl_hours ?? eff.session_ttl_hours ?? ''),
    max_token_lifetime: String(s.max_token_lifetime_days ?? 'none'),
    existing_tokens: undecided(),
    max_attachment_mib: String(s.max_attachment_mib ?? ''),
    max_project_attachments_mib: String(s.max_project_attachments_mib ?? ''),
    office_previews_enabled: !!s.office_previews_enabled,
    unsafe_previews_enabled: !!s.unsafe_previews_enabled,
    maintenance: {
      enabled: !!s.maintenance?.enabled,
      message: s.maintenance?.message ?? '',
      end: isoToLocal(s.maintenance?.expected_end_at),
    },
  };
}

/** The number typed. Anything else goes to the server as typed, so its message shows inline. */
function number(typed) {
  const text = String(typed ?? '').trim();
  return /^\d+$/.test(text) ? Number(text) : text;
}

/** The settings values a form describes, shaped like the API document. */
export function formValues(f) {
  return {
    instance_name: f.instance_name.trim(),
    logo_url: f.logo_url.trim() || null,
    default_theme: f.default_theme,
    default_project_visibility: f.default_project_visibility,
    personal_spaces_enabled: !!f.personal_spaces_enabled,
    public_access_enabled: !!f.public_access_enabled,
    banner: f.banner_on ? { message: f.banner.message, severity: f.banner.severity, expires_at: localToIso(f.banner.expires) } : null,
    // The list is only edited (and shown) in `domains` mode.
    signup: f.signup_source === 'settings' ? { mode: f.signup.mode, allowed_domains: f.signup.mode === 'domains' ? parseDomains(f.signup.domains) : [] } : null,
    session_ttl_hours: f.ttl_source === 'settings' ? number(f.session_ttl_hours) : null,
    max_token_lifetime_days: f.max_token_lifetime === 'none' ? null : Number(f.max_token_lifetime),
    max_attachment_mib: number(f.max_attachment_mib),
    max_project_attachments_mib: number(f.max_project_attachments_mib),
    office_previews_enabled: f.office_previews_enabled,
    unsafe_previews_enabled: f.unsafe_previews_enabled,
    maintenance: { enabled: !!f.maintenance.enabled, message: f.maintenance.message.trim() || null, expected_end_at: localToIso(f.maintenance.end) },
  };
}

const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);

/** PATCH body: the top-level keys whose value differs from `base`. */
export function toPatch(form, base) {
  const mine = formValues(form);
  // Compare through the same conversions, so formatting never counts as a change.
  const was = formValues(toForm(base));
  return Object.fromEntries(KEYS.filter((k) => !same(mine[k], was[k])).map((k) => [k, mine[k]]));
}

/**
 * Choose another maximum token lifetime. A decision about existing tokens
 * was for the maximum before it, so it has to be made again.
 */
export function chooseMaximum(form, value) {
  if (form.max_token_lifetime === value) return;
  form.max_token_lifetime = value;
  form.existing_tokens = undecided();
}

/** Does a request with `patch` shorten the maximum token lifetime of `doc`? */
function tightens(patch, doc) {
  const before = doc.max_token_lifetime_days ?? null;
  const after = patch.max_token_lifetime_days ?? null;
  return after !== null && (before === null || after < before);
}

/** Does the form shorten the maximum token lifetime of `base`? Then the administrator decides about existing tokens. */
export const mustDecide = (form, base) => tightens(toPatch(form, base), base);

/** `existing_tokens` of a request. */
export const tokenAction = ({ action, days }) => (action === 'grace' ? { action, days: Number(days) } : { action });

/** What is wrong with a decision about existing tokens (`path -> messages`). */
export function tokenActionErrors({ action, days }) {
  if (!action) return { 'existing_tokens.action': ['Choose what happens to existing tokens.'] };
  const n = /^\d+$/.test(String(days).trim()) ? Number(days) : 0;
  return action === 'grace' && (n < 1 || n > 365) ? { 'existing_tokens.days': ['must be between 1 and 365'] } : {};
}

const NOT_A_DOMAIN = /^(".*") is not a domain name (\(.*\))$/;

/** The server reports each bad domain separately, with the same guidance: say it once. */
function collapseDomains(messages) {
  const bad = messages.map((m) => NOT_A_DOMAIN.exec(m)).filter(Boolean);
  if (bad.length < 2) return messages;
  const names = bad.map((m) => m[1]);
  const list = `${names.slice(0, -1).join(', ')} and ${names.at(-1)}`;
  return [`${list} are not domain names ${bad[0][2]}`, ...messages.filter((m) => !NOT_A_DOMAIN.test(m))];
}

// The server's limits (MAX_BANNER, MAX_MAINTENANCE_MESSAGE in admin/settings/model.rs).
const MAX_BANNER = 4000;
const MAX_MAINTENANCE_MESSAGE = 1000;
// Rust's char::is_control (Unicode Cc), less newline, return and tab.
const CONTROL = /[\u0000-\u0008\u000B\u000C\u000E-\u001F\u007F-\u009F]/;

/** As the server's `markdown_errors`: 1 to `max` characters once trimmed, no control characters. */
function markdownErrors(s, max) {
  const out = [];
  const len = [...s.trim()].length;
  if (len === 0 || len > max) out.push(`must be 1 to ${max} characters`);
  if (CONTROL.test(s)) out.push('must not contain control characters');
  return out;
}

/** The checks the browser can make before saving (same rules and words as the server). */
export function localErrors(f, base) {
  const out = {};
  const add = (path, messages) => messages.length && (out[path] = messages);
  if (f.banner_on) add('banner.message', markdownErrors(f.banner.message, MAX_BANNER));
  if (f.maintenance.message.trim()) add('maintenance.message', markdownErrors(f.maintenance.message, MAX_MAINTENANCE_MESSAGE));
  const file = number(f.max_attachment_mib);
  const project = number(f.max_project_attachments_mib);
  if (file > project && project >= 1) {
    if ('max_attachment_mib' in toPatch(f, base)) add('max_attachment_mib', [`must not be more than the space per project (${project})`]);
    else add('max_project_attachments_mib', [`must be at least the size of the largest file (${file})`]);
  }
  if (mustDecide(f, base)) Object.assign(out, tokenActionErrors(f.existing_tokens));
  return out;
}

/** Validation errors (`path -> messages`) placed on form fields; anything else goes in a summary. */
export function fieldErrors(errors = {}) {
  const byField = {};
  const other = [];
  for (const [path, messages] of Object.entries(errors ?? {})) {
    const field = ALIASES[path] ?? path;
    if (field in FIELD_LABELS) byField[field] = [...new Set([...(byField[field] ?? []), ...messages])];
    else other.push({ path, label: FIELD_LABELS[path] ?? path, messages });
  }
  if (byField['signup.allowed_domains']) byField['signup.allowed_domains'] = collapseDomains(byField['signup.allowed_domains']);
  return { byField, other };
}

/** The form value behind an error path (`banner.expires_at` -> the "Hide after" input). */
function fieldValue(f, path) {
  const map = {
    'banner.message': f.banner.message,
    'banner.severity': f.banner.severity,
    'banner.expires_at': f.banner.expires,
    'signup.mode': [f.signup_source, f.signup.mode],
    'signup.allowed_domains': f.signup.domains,
    session_ttl_hours: [f.ttl_source, f.session_ttl_hours],
    max_token_lifetime_days: f.max_token_lifetime,
    // Each is checked against the other.
    max_attachment_mib: [f.max_attachment_mib, f.max_project_attachments_mib],
    max_project_attachments_mib: [f.max_project_attachments_mib, f.max_attachment_mib],
    'existing_tokens.action': [f.max_token_lifetime, f.existing_tokens.action],
    'existing_tokens.days': [f.max_token_lifetime, f.existing_tokens],
    'maintenance.enabled': f.maintenance.enabled,
    'maintenance.message': f.maintenance.message,
    'maintenance.expected_end_at': f.maintenance.end,
  };
  return JSON.stringify(path in map ? map[path] : f[path]);
}

/** A section switched off makes its fields' errors moot (nothing of it is saved). */
const switchedOff = (path, f) => (path.startsWith('banner.') && !f.banner_on) || (path.startsWith('maintenance.') && path !== 'maintenance.enabled' && !f.maintenance.enabled);

/**
 * The errors that still apply: a field's error goes away as soon as its
 * value differs from the one the server rejected (`atSave`), or its section
 * is switched off.
 */
export function currentErrors(byField, atSave, now) {
  if (!atSave) return byField;
  return Object.fromEntries(Object.entries(byField).filter(([path]) => !switchedOff(path, now) && fieldValue(atSave, path) === fieldValue(now, path)));
}

/** Is a field on screen for this form state? (Nested fields hide with their section.) */
function shown(path, f, base) {
  if (path.startsWith('existing_tokens.')) return mustDecide(f, base) && (path !== 'existing_tokens.days' || f.existing_tokens.action === 'grace');
  if (path.startsWith('banner.')) return f.banner_on;
  if (path === 'signup.allowed_domains') return f.signup_source === 'settings' && f.signup.mode === 'domains';
  if (path.startsWith('signup.')) return f.signup_source === 'settings';
  return true;
}

/** Field errors whose field isn't on screen, for the form-level summary. */
export function hiddenFieldErrors(byField, f, base) {
  return Object.entries(byField)
    .filter(([path]) => !shown(path, f, base))
    .map(([path, messages]) => ({ path, label: FIELD_LABELS[path] ?? path, messages }));
}

const cap = (s) => (s ? s[0].toUpperCase() + s.slice(1) : s);
const clip = (s, n = 60) => (s.length > n ? `${s.slice(0, n - 1)}…` : s);
const when = (iso) => (iso ? new Date(iso).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' }) : '');

/** Project visibility as the project dialogs say it. */
export const VISIBILITY_LABELS = { private: 'Members only', internal: 'Everyone signed on' };

const quoted = (s) => (s ? `“${clip(s)}”` : '');
const SIGNUP_MODES = { off: 'Off', open: 'Open to anyone', domains: 'Some email domains' };

/** A short human description of a setting's value (conflict dialog, audit). */
export function describeValue(key, v) {
  switch (key) {
    case 'logo_url':
      return v || 'None';
    case 'default_theme':
      return cap(v);
    case 'default_project_visibility':
      return VISIBILITY_LABELS[v] ?? cap(v);
    case 'personal_spaces_enabled':
    case 'public_access_enabled':
      return v ? 'On' : 'Off';
    case 'banner':
      return v ? `${cap(v.severity)}: ${quoted(v.message)}${v.expires_at ? ` until ${when(v.expires_at)}` : ''}` : 'No banner';
    case 'signup':
      if (!v) return 'Follow the environment';
      return v.mode === 'domains' ? `Allowed domains: ${v.allowed_domains.join(', ')}` : SIGNUP_MODES[v.mode] ?? v.mode;
    case 'session_ttl_hours':
      return v == null ? 'Follow the environment' : `${v} ${Number(v) === 1 ? 'hour' : 'hours'}`;
    case 'max_token_lifetime_days':
      return v == null ? 'No maximum' : lifetimeText(v);
    case 'max_attachment_mib':
    case 'max_project_attachments_mib':
      return `${v} MiB`;
    case 'office_previews_enabled':
    case 'unsafe_previews_enabled':
      return v ? 'On' : 'Off';
    case 'maintenance':
      if (!v?.enabled) return 'Off';
      return ['On', v.message && quoted(v.message), v.expected_end_at && `until ${when(v.expected_end_at)}`].filter(Boolean).join(', ');
    default:
      return String(v ?? '');
  }
}

/** Nested settings and their fields: merged and diffed one field at a time. */
const NESTED = {
  banner: ['message', 'severity', 'expires_at'],
  signup: ['mode', 'allowed_domains'],
  maintenance: ['enabled', 'message', 'expected_end_at'],
};
const NESTED_LABELS = {
  'banner.message': 'Banner message',
  'banner.severity': 'Banner severity',
  'banner.expires_at': 'Banner hides after',
  'signup.mode': 'Who can sign up',
  'signup.allowed_domains': 'Allowed domains',
  'maintenance.enabled': 'Maintenance mode',
  'maintenance.message': 'Maintenance message',
  'maintenance.expected_end_at': 'Maintenance expected end',
};

/** One nested field's value, described. */
export function describeField(path, v) {
  switch (path) {
    case 'banner.message':
    case 'maintenance.message':
      return quoted(v) || (path === 'maintenance.message' ? 'Default message' : 'None');
    case 'banner.expires_at':
    case 'maintenance.expected_end_at':
      return v ? when(v) : 'No end set';
    case 'banner.severity':
      return cap(v);
    case 'signup.mode':
      return SIGNUP_MODES[v] ?? v;
    case 'signup.allowed_domains':
      return v?.length ? v.join(', ') : 'None';
    case 'maintenance.enabled':
      return v ? 'On' : 'Off';
    default:
      return String(v ?? '');
  }
}

/** A known setting or nested field (`signup.mode`) by name, or null. */
export function settingLabel(path) {
  return (path.includes('.') ? NESTED_LABELS[path] : KEY_LABELS[path]) ?? null;
}

/**
 * A known setting or nested field described in words, or null when unknown.
 * A nested field whose setting is unset reads as that setting ('No banner').
 */
export function describeSetting(path, v, parentSet = true) {
  const [key, field] = path.split('.');
  if (!KEYS.includes(key) || (field && !NESTED[key]?.includes(field))) return null;
  if (!field) return describeValue(key, v) || 'Not set';
  return parentSet ? describeField(path, v) : describeValue(key, null);
}

/**
 * Three-way merge of one setting: their value, plus the parts you changed
 * since `base`. Nested objects merge field by field; switching one on or off
 * (null <-> object) takes your whole value.
 */
function mergeKey(key, base, theirs, mine) {
  if (same(mine, base)) return theirs;
  const fields = NESTED[key];
  if (!fields || mine == null || base == null || theirs == null) return mine;
  const out = { ...theirs };
  for (const f of fields) if (!same(mine[f], base[f])) out[f] = mine[f];
  return out;
}

/** Your changes since `base`, merged onto `theirs`: { key: mergedValue } for every key you changed. */
function mergedValues(base, theirs, form) {
  const b = formValues(toForm(base));
  const t = formValues(toForm(theirs));
  const m = formValues(form);
  return Object.fromEntries(KEYS.filter((k) => !same(m[k], b[k])).map((k) => [k, mergeKey(k, b[k], t[k], m[k])]));
}

/**
 * PATCH body for "save mine on top" after a 409: only what you changed,
 * merged onto their document so nothing only they changed is lost.
 */
export function mergePatch(base, theirs, form) {
  const t = formValues(toForm(theirs));
  return Object.fromEntries(Object.entries(mergedValues(base, theirs, form)).filter(([k, v]) => !same(v, t[k])));
}

/**
 * The PATCH body to save the form: what you changed since `base`, on top of
 * `theirs` (after a 409), and the decision about existing tokens if one is due.
 */
export function requestBody(form, base, theirs = base) {
  const patch = mergePatch(base, theirs, form);
  return tightens(patch, theirs) ? { ...patch, existing_tokens: tokenAction(form.existing_tokens) } : patch;
}

const sameMaximum = (a, b) => (a.max_token_lifetime_days ?? null) === (b.max_token_lifetime_days ?? null);

/**
 * Your unsaved edits moved onto a newer document (e.g. after toggling
 * maintenance elsewhere). A decision about existing tokens stays only if the
 * maximum it was made against does.
 */
export function rebaseForm(form, oldBase, newBase) {
  const next = toForm({ ...newBase, ...mergedValues(oldBase, newBase, form) });
  if (sameMaximum(oldBase, newBase)) next.existing_tokens = { ...form.existing_tokens };
  return next;
}

/**
 * Both you and they changed the maximum token lifetime: what you decided
 * about existing tokens may no longer be needed, or a decision may be needed
 * that you were not asked for. Yours can't simply be saved on top.
 */
export const maximumMoved = (base, theirs, form) => 'max_token_lifetime_days' in toPatch(form, base) && !sameMaximum(base, theirs);

/** 'on' or 'off' when a patch switches maintenance mode, else null. */
export function maintenanceChange(patch, base) {
  const next = patch?.maintenance?.enabled;
  if (next === undefined || next === !!base?.maintenance?.enabled) return null;
  return next ? 'on' : 'off';
}

/**
 * The rows of the "someone else changed these settings" dialog: every
 * setting (nested ones field by field) that differs between theirs and yours,
 * flagging those both of you changed. None when you made the same changes.
 * @param {any} base the document you started editing
 * @param {any} theirs the current document (from the 409)
 * @param {any} form your edits
 */
export function conflictRows(base, theirs, form) {
  const b = formValues(toForm(base));
  const t = formValues(toForm(theirs));
  const m = formValues(form);
  const row = (key, label, bv, tv, mv, describe) => {
    const byThem = !same(tv, bv);
    const byYou = !same(mv, bv);
    if (same(tv, mv)) return [];
    return [{ key, label, theirs: describe(tv), mine: describe(mv), changedBy: byThem && byYou ? 'both' : byThem ? 'them' : 'you', clash: byThem && byYou }];
  };
  return KEYS.flatMap((key) => {
    const fields = NESTED[key];
    if (fields && b[key] && t[key] && m[key]) {
      return fields.flatMap((f) => row(`${key}.${f}`, NESTED_LABELS[`${key}.${f}`], b[key][f], t[key][f], m[key][f], (v) => describeField(`${key}.${f}`, v)));
    }
    return row(key, KEY_LABELS[key], b[key], t[key], m[key], (v) => describeValue(key, v));
  });
}
