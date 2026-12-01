// User-account vocabulary shared by the users screens.

export const SOURCE_LABELS = { local: 'Password', ldap: 'LDAP', oidc: 'OpenID Connect', saml: 'SAML' };

/** "this is the last active administrator; promote …" -> "This is the last active administrator; promote ….". */
export function sentence(s) {
  const t = String(s ?? '').trim();
  if (!t) return t;
  return t[0].toUpperCase() + t.slice(1) + (/[.!?]$/.test(t) ? '' : '.');
}

/** Explain a refused account change in words an administrator can act on. */
export function explainUserError(err, action) {
  if (err?.status === 409) return sentence(err.problem?.detail || `Can't ${action}: it conflicts with the account's current state`);
  if (err?.status === 404) return 'This account no longer exists.';
  return sentence(err?.message ?? `Couldn't ${action}`);
}
