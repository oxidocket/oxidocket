// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { SSO_ERRORS, ssoErrorMessage, takeSsoError } from './ssoErrors.js';

// Every code the server can send (crates/oxidocket: api/sso/login.rs fail(…),
// sso::flow::FlowError::code, sso::provision::LoginError::code).
const SERVER_CODES = [
  'idp_unavailable',
  'idp_misconfigured',
  'idp_denied',
  'idp_error',
  'saml_rejected',
  'saml_replayed',
  'login_expired',
  'login_wrong_browser',
  'email_conflict',
  'not_provisioned',
  'account_inactive',
  'missing_subject',
];

function fakeWindow(href) {
  const calls = [];
  return {
    calls,
    location: { href },
    history: { state: { keep: 1 }, replaceState: (...args) => calls.push(args) },
  };
}

describe('sso errors', () => {
  it('has a friendly message for every server code', () => {
    for (const code of SERVER_CODES) {
      expect(SSO_ERRORS[code], code).toBeTruthy();
      expect(SSO_ERRORS[code]).not.toMatch(/_/);
    }
  });

  it('falls back for unknown codes and ignores prototype keys', () => {
    expect(ssoErrorMessage('brand_new')).toMatch(/didn't work/);
    expect(ssoErrorMessage('toString')).toMatch(/didn't work/);
    expect(ssoErrorMessage('')).toBeNull();
  });

  it('takes the parameter out of the URL and keeps the rest', () => {
    const win = fakeWindow('http://x.test/login?next=%2Fprojects&sso_error=idp_unavailable#top');
    expect(takeSsoError(win)).toBe(SSO_ERRORS.idp_unavailable);
    expect(win.calls).toEqual([[{ keep: 1 }, '', '/login?next=%2Fprojects#top']]);
  });

  it('does nothing without the parameter', () => {
    const win = fakeWindow('http://x.test/login?next=%2F');
    expect(takeSsoError(win)).toBeNull();
    expect(win.calls).toEqual([]);
  });

  it('shows the fallback for an empty code', () => {
    const win = fakeWindow('http://x.test/login?sso_error=');
    expect(takeSsoError(win)).toMatch(/didn't work/);
  });
});
