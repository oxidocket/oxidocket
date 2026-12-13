// SPDX-License-Identifier: MPL-2.0

// How people get in: the server's sign-in methods for a user, lock-out dry
// runs, and provider edits that break sign-in until the IdP side matches.
import { SOURCE_LABELS } from './users.js';
import { plural } from './text.js';

/**
 * A user's ways in, from `sign_in_method` / `sign_in_methods` (admin user
 * views). Null when the server didn't send them.
 * @returns {{ state: 'sso'|'password'|'none', text: string, unproven: string[] } | null}
 */
export function signInSummary(user) {
  const methods = user?.sign_in_methods;
  if (!Array.isArray(methods) || !user.sign_in_method) return null;
  if (!methods.length) return { state: 'none', text: 'Nothing: no password and no enabled sign-on provider', unproven: [] };
  const unproven = [];
  const parts = methods.map((m) => {
    if (m.method === 'password') return 'Password';
    const name = m.provider_name ?? 'a deleted provider';
    if (m.proven === false) unproven.push(name);
    return `${name} (${SOURCE_LABELS[m.method] ?? m.method}${m.proven === false ? ', not used yet' : ''})`;
  });
  return { state: user.sign_in_method, text: parts.join(' or '), unproven };
}

/**
 * Whether a lock-out dry run (`…/impact`) allows the change. Anything but a
 * clear answer blocks it: a failed check must never read as "nobody affected".
 */
export function impactVerdict(impact) {
  if (!impact || impact instanceof Error || typeof impact.locks_out_all_admins !== 'boolean') {
    return { blocked: true, affected: null, admins: null, reason: 'We couldn’t check who would be locked out, so this is blocked for now. Try again in a moment.' };
  }
  if (impact.locks_out_all_admins) {
    return { blocked: true, affected: impact.affected_users, admins: impact.affected_admins, reason: 'No administrator could sign on afterwards.' };
  }
  return { blocked: false, affected: impact.affected_users ?? 0, admins: impact.affected_admins ?? 0, reason: '' };
}

/** Per kind: config fields that must match the identity provider's side. */
const CRITICAL = {
  saml: { idp_certificate: 'IdP signing certificate', idp_entity_id: 'IdP entity ID', idp_sso_url: 'Single sign-on URL' },
  oidc: { issuer_url: 'Issuer URL', client_id: 'Client ID' },
  ldap: { url: 'Server URL', user_base_dn: 'User search base', id_attribute: 'Unique ID attribute' },
};

const norm = (v) => (v == null ? '' : String(v).trim());

/** Labels of critical fields an edit changes (sign-ins fail until the IdP matches). */
export function criticalChanges(provider, next) {
  if (!provider) return [];
  const fields = CRITICAL[provider.kind] ?? {};
  return Object.entries(fields)
    .filter(([key]) => norm(provider.config?.[key]) !== norm(next.config?.[key]))
    .map(([, label]) => label);
}

/**
 * For an edit of critical settings (labels) on a provider people are linked
 * to: their identities stop matching. Null when nobody is linked.
 */
export function linkedNote(linkedUsers, labels) {
  if (!linkedUsers || !labels.length) return null;
  const what = labels.length === 1 ? `the ${labels[0]}` : `these settings (${labels.join(', ')})`;
  return `${plural(linkedUsers, 'linked user')} won’t match if ${what} change${labels.length === 1 ? 's' : ''}: they would have to be linked again.`;
}
