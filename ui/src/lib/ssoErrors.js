// SPDX-License-Identifier: MPL-2.0

// Single sign-on failures come back as `/login?sso_error=<code>` (the server
// never puts details in the URL; they are in its log). Map each code to a
// sentence a person can act on, and take the parameter out of the address
// bar so a reload or a bookmark doesn't show a stale error.

/** @type {Record<string, string>} */
export const SSO_ERRORS = {
  idp_unavailable: "We couldn't reach your sign-in provider. Try again in a moment, or ask your administrator to check it.",
  idp_misconfigured: "This sign-in provider isn't set up correctly yet. Ask your administrator to test it.",
  idp_denied: 'Sign-in was cancelled or refused at your sign-in provider.',
  idp_error: "Your sign-in provider's answer couldn't be verified. Try again; if it keeps happening, tell your administrator.",
  saml_rejected: "Your sign-in provider's answer couldn't be verified. Try again; if it keeps happening, tell your administrator.",
  saml_replayed: 'That sign-in was already used. Start again.',
  login_expired: 'That sign-in took too long or was already used. Start again.',
  login_wrong_browser: 'That sign-in was started in a different browser or tab that has since closed. Start again here.',
  email_conflict: 'An account with your email address already exists. Ask an administrator to link it to your sign-in provider.',
  not_provisioned: "You don't have an account yet. Ask an administrator to create one for you.",
  account_inactive: 'Your account is deactivated. Ask an administrator to reactivate it.',
  missing_subject: "Your sign-in provider didn't say who you are. Tell your administrator.",
};

const FALLBACK = "Single sign-on didn't work. Try again, or ask your administrator.";

/** The message for a code; unknown (or newer) codes get a generic one. */
export function ssoErrorMessage(code) {
  if (!code) return null;
  return Object.hasOwn(SSO_ERRORS, code) ? SSO_ERRORS[code] : FALLBACK;
}

/**
 * Read `sso_error` from the current URL, remove it (keeping the rest of the
 * URL and the history entry), and return its message, or null.
 * @param {{ location: Location, history: History }} [win]
 */
export function takeSsoError(win = globalThis.window) {
  if (!win?.location) return null;
  const url = new URL(win.location.href);
  const code = url.searchParams.get('sso_error');
  if (code === null) return null;
  url.searchParams.delete('sso_error');
  win.history?.replaceState(win.history.state, '', url.pathname + url.search + url.hash);
  return ssoErrorMessage(code) ?? FALLBACK;
}
