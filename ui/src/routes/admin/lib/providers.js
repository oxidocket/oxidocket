// SPDX-License-Identifier: MPL-2.0

// Sign-in provider (SSO) forms: field specs per kind, and conversion between
// the API's provider (config + write-only secrets) and an editable form.
// Field specs mirror the server's LdapConfig/OidcConfig/SamlConfig; empty
// optional fields are left out so the server applies its defaults.

/**
 * @typedef {{ key: string, label: string, type?: 'text'|'textarea'|'bool'|'number'|'list', required?: boolean,
 *             default?: any, hint?: string, placeholder?: string, advanced?: boolean }} FieldSpec
 */

/** @type {Record<string, FieldSpec[]>} */
const FIELDS = {
  ldap: [
    { key: 'url', label: 'Server URL', required: true, placeholder: 'ldaps://ad.example.org:636', hint: 'ldap:// or ldaps://' },
    { key: 'starttls', label: 'Upgrade ldap:// with StartTLS', type: 'bool', default: false, hint: 'Recommended when not using ldaps://.' },
    { key: 'bind_dn', label: 'Service account DN', placeholder: 'cn=oxidocket,ou=services,dc=example,dc=org', hint: 'Used to search for users. Leave empty to search anonymously.' },
    { key: 'user_base_dn', label: 'User search base', required: true, placeholder: 'ou=people,dc=example,dc=org' },
    { key: 'user_filter', label: 'User filter', default: '(&(objectClass=person)(uid={username}))', hint: '{username} is replaced by the escaped login name.' },
    { key: 'id_attribute', label: 'Unique ID attribute', default: 'entryUUID', hint: 'objectGUID on Active Directory.', advanced: true },
    { key: 'group_base_dn', label: 'Group search base', placeholder: 'ou=groups,dc=example,dc=org', advanced: true },
    { key: 'group_filter', label: 'Group filter', default: '(|(member={dn})(uniqueMember={dn})(memberUid={username}))', advanced: true },
    { key: 'group_name_attribute', label: 'Group name attribute', default: 'cn', advanced: true },
    { key: 'timeout_seconds', label: 'Timeout (seconds)', type: 'number', default: 10, advanced: true },
    { key: 'ca_certificate', label: 'CA certificate (PEM)', type: 'textarea', hint: 'Empty uses the system’s trusted roots.', advanced: true },
  ],
  oidc: [
    { key: 'issuer_url', label: 'Issuer URL', required: true, placeholder: 'https://id.example.org/realms/acme', hint: '<issuer>/.well-known/openid-configuration must exist.' },
    { key: 'client_id', label: 'Client ID', required: true },
    { key: 'scopes', label: 'Scopes', type: 'list', default: ['openid', 'email', 'profile'], hint: 'One per line. openid is always sent.', advanced: true },
    { key: 'id_token_signing_algs', label: 'Accepted signing algorithms', type: 'list', default: ['RS256', 'RS384', 'RS512', 'PS256', 'PS384', 'PS512', 'ES256', 'ES384', 'ES512', 'EdDSA'], hint: 'One per line. Listing HS256 opts in to client-secret signatures.', advanced: true },
  ],
  saml: [
    { key: 'idp_entity_id', label: 'Identity provider entity ID', required: true },
    { key: 'idp_sso_url', label: 'Single sign-on URL', required: true, hint: 'The IdP’s HTTP-Redirect binding URL.' },
    { key: 'idp_certificate', label: 'Identity provider signing certificate (PEM)', type: 'textarea', required: true },
    { key: 'sp_entity_id', label: 'Our entity ID', hint: 'Defaults to the metadata URL.', advanced: true },
    { key: 'name_id_format', label: 'NameID format', placeholder: 'urn:oasis:names:tc:SAML:2.0:nameid-format:persistent', advanced: true },
    { key: 'sign_requests', label: 'Sign authentication requests', type: 'bool', default: false, advanced: true },
    { key: 'sp_certificate', label: 'Our signing certificate (PEM)', type: 'textarea', hint: 'Published in our metadata when requests are signed.', advanced: true },
  ],
};

/** Attribute mapping and provisioning, common to every kind. */
const MAPPING = [
  { key: 'username', label: 'Username attribute', hint: 'Empty uses the provider’s default.' },
  { key: 'email', label: 'Email attribute' },
  { key: 'display_name', label: 'Display name attribute' },
  { key: 'groups', label: 'Groups attribute', hint: 'Empty turns group mapping off.' },
  { key: 'admin_groups', label: 'Administrator groups', type: 'list', default: [], hint: 'One per line. Members become administrators; everyone else loses admin rights at sign-in. Empty: manage admins here.' },
  { key: 'auto_create', label: 'Create accounts on first sign-in', type: 'bool', default: true },
];

/** The write-only secret each kind takes. */
export const SECRET_FOR = { ldap: 'bind_password', oidc: 'client_secret', saml: 'sp_private_key' };
export const SECRET_LABELS = { bind_password: 'Service account password', client_secret: 'Client secret', sp_private_key: 'Our private key (PEM)' };

export const fieldsFor = (kind) => FIELDS[kind] ?? [];
export const MAPPING_FIELDS = MAPPING;

function toInput(spec, v) {
  const value = v ?? spec.default;
  if (spec.type === 'bool') return !!value;
  if (spec.type === 'list') return (value ?? []).join('\n');
  return value == null ? '' : String(value);
}

function fromInput(spec, v) {
  if (spec.type === 'bool') return !!v;
  if (spec.type === 'list') return String(v ?? '').split(/[\n,]+/).map((s) => s.trim()).filter(Boolean);
  const s = String(v ?? '').trim();
  if (!s) return undefined;
  return spec.type === 'number' && /^\d+$/.test(s) ? Number(s) : s;
}

/**
 * The form's values over `base` (the stored config): keys the form doesn't
 * know are kept (a newer server may have added them); known keys left empty
 * are removed so the server applies its default.
 */
function collect(specs, values, base = {}) {
  const out = { ...base };
  for (const spec of specs) {
    const v = fromInput(spec, values[spec.key]);
    if (v === undefined) delete out[spec.key];
    else out[spec.key] = v;
  }
  return out;
}

/** An editable form for a provider (or a new one of `kind`). */
export function providerForm(provider, kind = provider?.kind ?? 'oidc') {
  const config = provider?.config ?? {};
  const secret = SECRET_FOR[kind];
  return {
    kind,
    name: provider?.name ?? '',
    // New providers start off: they go live after a passing test.
    enabled: provider?.enabled ?? false,
    position: String(provider?.position ?? 0),
    config: Object.fromEntries(fieldsFor(kind).map((s) => [s.key, toInput(s, config[s.key])])),
    mapping: Object.fromEntries(MAPPING.map((s) => [s.key, toInput(s, config.mapping?.[s.key])])),
    /** keep: leave the stored secret alone; replace: send `value`; clear: send null. */
    secrets: secret ? { [secret]: { mode: 'keep', value: '' } } : {},
    secretsSet: provider?.secrets_set ?? [],
  };
}

/**
 * The create (POST) or update (PATCH) body for a form. Config is sent whole
 * (the server replaces it), built over `base`, the stored config.
 */
export function providerBody(form, { create, base = {} }) {
  const position = /^-?\d+$/.test(String(form.position).trim()) ? Number(form.position) : form.position;
  const { mapping: baseMapping, ...baseConfig } = base ?? {};
  const body = {
    ...(create ? { kind: form.kind, ...(form.id ? { id: form.id } : {}) } : {}),
    name: form.name.trim(),
    enabled: !!form.enabled,
    position,
    config: { ...collect(fieldsFor(form.kind), form.config, baseConfig), mapping: collect(MAPPING, form.mapping, baseMapping ?? {}) },
  };
  const secrets = {};
  for (const [name, s] of Object.entries(form.secrets)) {
    if (s.mode === 'replace' && s.value.trim()) secrets[name] = s.value.trim();
    else if (s.mode === 'clear' && !create) secrets[name] = null;
  }
  if (Object.keys(secrets).length) body.secrets = secrets;
  return body;
}

// ---- test results stay with the provider (on this device) until it changes

const TESTS = 'oxidocket.admin.providerTests';
const local = () => globalThis.localStorage;

/** Stored results by provider id: `{ ok, message, detail?, at, version }`. */
export function readTests(storage = local()) {
  try {
    return JSON.parse(storage?.getItem(TESTS) ?? '{}') ?? {};
  } catch {
    return {};
  }
}

/** `tests` plus `result` for provider `p` (stamped with its version), also saved to storage. */
export function rememberTest(tests, p, result, storage = local()) {
  const next = { ...tests, [p.id]: { ok: !!result.ok, message: result.message, detail: result.detail, at: new Date().toISOString(), version: p.updated_at } };
  try {
    storage?.setItem(TESTS, JSON.stringify(next));
  } catch {
    /* storage blocked: kept for this visit */
  }
  return next;
}

/**
 * After a change that doesn't touch what a test checks (turning it on or
 * off): keep `before`'s current result for `after`, the new version.
 */
export function carryTest(tests, before, after, storage = local()) {
  const t = lastTest(tests, before);
  if (!t || before.id !== after.id) return tests;
  const next = { ...tests, [after.id]: { ...t, version: after.updated_at } };
  try {
    storage?.setItem(TESTS, JSON.stringify(next));
  } catch {
    /* storage blocked: kept for this visit */
  }
  return next;
}

/** The last result for `p`, or null if none or it was for an older version. */
export function lastTest(tests, p) {
  const t = tests?.[p.id];
  return t && t.version === p.updated_at ? t : null;
}

/** POST …/test; a request failure reads as a failed test. */
export function runTest(api, p) {
  return api.post(`/admin/auth-providers/${encodeURIComponent(p.id)}/test`).catch((e) => ({ ok: false, message: e.message }));
}

/** Why turning on a provider deserves a second thought, or null after a passing test. */
export function enableWarning(test) {
  if (!test) return 'It hasn’t been tested since it was last changed. People may not be able to sign in with it.';
  // The result itself is shown next to this warning.
  if (!test.ok) return 'Its last test failed, so people may not be able to sign in with it.';
  return null;
}

// Settings that decide where a stored secret is sent (mirrors the server's
// rule): changing one requires typing the secret again.
const SECRET_DESTINATION = { ldap: ['url', 'starttls', 'ca_certificate', 'bind_dn'], oidc: ['issuer_url', 'client_id'], saml: ['idp_entity_id', 'idp_sso_url'] };
const SHORT_LABELS = { starttls: 'StartTLS' };
const same = (a, b) => String(a ?? '').trim() === String(b ?? '').trim();

/**
 * The server's "must be re-entered" field error for an edit body, checked
 * before saving so a review step isn't followed by a 422. Null if fine.
 */
export function secretReentry(provider, body) {
  const name = SECRET_FOR[provider?.kind];
  if (!name || !provider.secrets_set?.includes(name) || (body.secrets && name in body.secrets)) return null;
  const changed = SECRET_DESTINATION[provider.kind].filter((k) => !same(provider.config?.[k] ?? (k === 'starttls' ? false : ''), body.config?.[k] ?? (k === 'starttls' ? false : '')));
  if (!changed.length) return null;
  const labels = changed.map((k) => SHORT_LABELS[k] ?? fieldsFor(provider.kind).find((s) => s.key === k)?.label ?? k);
  return { [`secrets.${name}`]: [`must be re-entered because ${labels.join(', ')} changed`] };
}
