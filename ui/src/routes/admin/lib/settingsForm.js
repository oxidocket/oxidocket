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

export const KEYS = ['instance_name', 'logo_url', 'default_theme', 'default_project_visibility', 'banner', 'signup', 'session_ttl_hours', 'maintenance'];

export const KEY_LABELS = {
  instance_name: 'Instance name',
  logo_url: 'Logo',
  default_theme: 'Default theme',
  default_project_visibility: 'New project visibility',
  banner: 'Announcement banner',
  signup: 'Sign-up',
  session_ttl_hours: 'Session length',
  maintenance: 'Maintenance mode',
};

export const FIELD_LABELS = {
  instance_name: 'Instance name',
  logo_url: 'Logo URL',
  default_theme: 'Default theme',
  default_project_visibility: 'New project visibility',
  'banner.message': 'Message',
  'banner.severity': 'Severity',
  'banner.expires_at': 'Hide after',
  'signup.mode': 'Who can sign up',
  'signup.allowed_domains': 'Allowed domains',
  session_ttl_hours: 'Session length',
  'maintenance.enabled': 'Maintenance mode',
  'maintenance.message': 'Message for users',
  'maintenance.expected_end_at': 'Expected end',
};
/** A bare nested key's errors show on its main field. */
const ALIASES = { banner: 'banner.message', signup: 'signup.mode', maintenance: 'maintenance.enabled' };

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

/** The editable form model for a settings document (`GET /admin/settings`). */
export function toForm(s) {
  const eff = s.effective ?? {};
  const signup = s.signup ?? eff.signup ?? { mode: 'off', allowed_domains: [] };
  return {
    instance_name: s.instance_name ?? '',
    logo_url: s.logo_url ?? '',
    default_theme: s.default_theme ?? 'dark',
    default_project_visibility: s.default_project_visibility ?? 'private',
    banner_on: !!s.banner,
    banner: { message: s.banner?.message ?? '', severity: s.banner?.severity ?? 'info', expires: isoToLocal(s.banner?.expires_at) },
    signup_source: s.signup ? 'settings' : 'environment',
    signup: { mode: signup.mode ?? 'off', domains: (signup.allowed_domains ?? []).join('\n') },
    ttl_source: s.session_ttl_hours == null ? 'environment' : 'settings',
    session_ttl_hours: String(s.session_ttl_hours ?? eff.session_ttl_hours ?? ''),
    maintenance: {
      enabled: !!s.maintenance?.enabled,
      message: s.maintenance?.message ?? '',
      end: isoToLocal(s.maintenance?.expected_end_at),
    },
  };
}

/** The settings values a form describes, shaped like the API document. */
export function formValues(f) {
  const ttl = String(f.session_ttl_hours ?? '').trim();
  return {
    instance_name: f.instance_name.trim(),
    logo_url: f.logo_url.trim() || null,
    default_theme: f.default_theme,
    default_project_visibility: f.default_project_visibility,
    banner: f.banner_on ? { message: f.banner.message, severity: f.banner.severity, expires_at: localToIso(f.banner.expires) } : null,
    // The list is only edited (and shown) in `domains` mode.
    signup: f.signup_source === 'settings' ? { mode: f.signup.mode, allowed_domains: f.signup.mode === 'domains' ? parseDomains(f.signup.domains) : [] } : null,
    // A non-number goes to the server as typed, so its message shows inline.
    session_ttl_hours: f.ttl_source === 'settings' ? (/^\d+$/.test(ttl) ? Number(ttl) : ttl) : null,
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

/** Validation errors (`path -> messages`) placed on form fields; anything else goes in a summary. */
export function fieldErrors(errors = {}) {
  const byField = {};
  const other = [];
  for (const [path, messages] of Object.entries(errors ?? {})) {
    const field = ALIASES[path] ?? path;
    if (field in FIELD_LABELS) byField[field] = [...(byField[field] ?? []), ...messages];
    else other.push({ path, label: FIELD_LABELS[path] ?? path, messages });
  }
  return { byField, other };
}

/** Is a field on screen for this form state? (Nested fields hide with their section.) */
function shown(path, f) {
  if (path.startsWith('banner.')) return f.banner_on;
  if (path === 'signup.allowed_domains') return f.signup_source === 'settings' && f.signup.mode === 'domains';
  if (path.startsWith('signup.')) return f.signup_source === 'settings';
  return true;
}

/** Field errors whose field isn't on screen, for the form-level summary. */
export function hiddenFieldErrors(byField, f) {
  return Object.entries(byField)
    .filter(([path]) => !shown(path, f))
    .map(([path, messages]) => ({ path, label: FIELD_LABELS[path] ?? path, messages }));
}

const cap = (s) => (s ? s[0].toUpperCase() + s.slice(1) : s);
const clip = (s, n = 60) => (s.length > n ? `${s.slice(0, n - 1)}…` : s);
const when = (iso) => (iso ? new Date(iso).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' }) : '');

/** A short human description of a setting's value (conflict dialog, audit). */
export function describeValue(key, v) {
  switch (key) {
    case 'logo_url':
      return v || 'None';
    case 'default_theme':
    case 'default_project_visibility':
      return cap(v);
    case 'banner':
      return v ? `${cap(v.severity)}: “${clip(v.message)}”${v.expires_at ? ` until ${when(v.expires_at)}` : ''}` : 'No banner';
    case 'signup':
      if (!v) return 'Follow the environment';
      return v.mode === 'domains' ? `Allowed domains: ${v.allowed_domains.join(', ')}` : v.mode === 'open' ? 'Open to anyone' : 'Off';
    case 'session_ttl_hours':
      return v == null ? 'Follow the environment' : `${v} ${Number(v) === 1 ? 'hour' : 'hours'}`;
    case 'maintenance':
      return v?.enabled ? `On${v.expected_end_at ? ` until ${when(v.expected_end_at)}` : ''}` : 'Off';
    default:
      return String(v ?? '');
  }
}

/**
 * The rows of the "someone else changed these settings" dialog: every
 * setting they or you changed since `base`, flagging true clashes.
 * @param {any} base the document you started editing
 * @param {any} theirs the current document (from the 409)
 * @param {any} form your edits
 */
export function conflictRows(base, theirs, form) {
  const b = formValues(toForm(base));
  const t = formValues(toForm(theirs));
  const m = formValues(form);
  return KEYS.flatMap((key) => {
    const byThem = !same(t[key], b[key]);
    const byYou = !same(m[key], b[key]);
    if (!byThem && !byYou) return [];
    return [
      {
        key,
        label: KEY_LABELS[key],
        theirs: describeValue(key, t[key]),
        mine: describeValue(key, m[key]),
        changedBy: byThem && byYou ? 'both' : byThem ? 'them' : 'you',
        clash: byThem && byYou && !same(t[key], m[key]),
      },
    ];
  });
}
