// SPDX-License-Identifier: MPL-2.0

// User-account vocabulary shared by the users screens.

export const SOURCE_LABELS = { local: 'Password', ldap: 'LDAP', oidc: 'OpenID Connect', saml: 'SAML' };

/** "this is the last active administrator; promote …" -> "This is the last active administrator; promote ….". */
export function sentence(s) {
  const t = String(s ?? '').trim();
  if (!t) return t;
  return t[0].toUpperCase() + t.slice(1) + (/[.!?]$/.test(t) ? '' : '.');
}

/** Project roles, as shown next to a membership. */
export const ROLE_LABELS = { viewer: 'Viewer', member: 'Member', admin: 'Project admin' };

/**
 * Explain a sign-in lockout (`User.lockout`) to an administrator.
 * @param {{ everywhere: boolean, failed_attempts: number, until: string }} lockout
 * @param {(iso: string) => string} formatTime
 */
export function lockoutText(lockout, formatTime) {
  const n = lockout.failed_attempts;
  const tries = `${n} failed sign-in${n === 1 ? '' : 's'}`;
  const until = formatTime(lockout.until);
  return lockout.everywhere
    ? `${tries} from many addresses. Nobody can sign in to this account until ${until}.`
    : `${tries}. Blocked from the address they came from until ${until}; they can still sign in from elsewhere.`;
}

/** Explain a refused account change in words an administrator can act on. */
export function explainUserError(err, action) {
  if (err?.status === 409) return sentence(err.problem?.detail || `Can't ${action}: it conflicts with the account's current state`);
  if (err?.status === 404) return 'This account no longer exists.';
  return sentence(err?.message ?? `Couldn't ${action}`);
}
