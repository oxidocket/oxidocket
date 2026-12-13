// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { criticalChanges, impactVerdict, linkedNote, signInSummary } from './signin.js';

describe('signInSummary', () => {
  it('describes password, SSO and nothing', () => {
    expect(signInSummary({ sign_in_method: 'password', sign_in_methods: [{ method: 'password' }] })).toEqual({ state: 'password', text: 'Password', unproven: [] });
    const sso = signInSummary({ sign_in_method: 'sso', sign_in_methods: [{ method: 'saml', provider_id: 'p', provider_name: 'Acme ADFS', proven: true }] });
    expect(sso).toMatchObject({ state: 'sso', text: 'Acme ADFS (SAML)' });
    expect(signInSummary({ sign_in_method: 'none', sign_in_methods: [] })).toMatchObject({ state: 'none', text: 'Nothing: no password and no enabled sign-in provider' });
  });

  it('flags linked identities that have never been used', () => {
    const s = signInSummary({
      sign_in_method: 'sso',
      sign_in_methods: [{ method: 'password' }, { method: 'oidc', provider_id: 'k', provider_name: 'Keycloak', proven: false }],
    });
    expect(s.text).toBe('Password or Keycloak (OpenID Connect, not used yet)');
    expect(s.unproven).toEqual(['Keycloak']);
  });

  it('is unknown on servers or views without the fields', () => {
    expect(signInSummary({ auth_source: 'local' })).toBeNull();
  });
});

describe('impactVerdict', () => {
  it('blocks when every admin would be locked out', () => {
    expect(impactVerdict({ affected_users: 3, affected_admins: 1, locks_out_all_admins: true })).toMatchObject({ blocked: true });
  });
  it('allows otherwise, with the counts', () => {
    expect(impactVerdict({ affected_users: 2, affected_admins: 0, locks_out_all_admins: false })).toEqual({ blocked: false, affected: 2, admins: 0, reason: '' });
  });
  it('validator scenario: an SSO-only admin on a disabled provider and an unreachable LDAP block turning off passwords', () => {
    // The admin's auth_source is "oidc" but the provider is off; LDAP is on but unreachable.
    // Only the server's dry run knows: it says no admin could sign in.
    expect(impactVerdict({ affected_users: 162, affected_admins: 7, locks_out_all_admins: true })).toMatchObject({ blocked: true, reason: 'No administrator could sign in afterwards.' });
    // And if the dry run itself fails (e.g. the server times out), it's still blocked.
    expect(impactVerdict(Object.assign(new Error('Gateway Timeout'), { status: 504 })).blocked).toBe(true);
  });

  it('treats a failed or missing dry run as blocked, never as zero', () => {
    expect(impactVerdict(new Error('boom'))).toMatchObject({ blocked: true, reason: expect.stringMatching(/couldn’t check/) });
    expect(impactVerdict(null)).toMatchObject({ blocked: true });
    expect(impactVerdict({})).toMatchObject({ blocked: true });
  });
});

describe('criticalChanges', () => {
  const saml = { kind: 'saml', enabled: true, config: { idp_entity_id: 'e', idp_sso_url: 'https://idp/sso', idp_certificate: 'CERT', name_id_format: null } };
  it('lists edits that break sign-in until the IdP matches', () => {
    expect(criticalChanges(saml, { kind: 'saml', config: { ...saml.config, idp_certificate: 'NEW', name_id_format: 'x' } })).toEqual(['IdP signing certificate']);
    const oidc = { kind: 'oidc', config: { issuer_url: 'https://a', client_id: 'x' } };
    expect(criticalChanges(oidc, { kind: 'oidc', config: { issuer_url: 'https://b', client_id: 'y' } })).toEqual(['Issuer URL', 'Client ID']);
  });
  it('is empty for new providers and harmless edits', () => {
    expect(criticalChanges(null, { kind: 'saml', config: {} })).toEqual([]);
    expect(criticalChanges(saml, { kind: 'saml', config: { ...saml.config } })).toEqual([]);
  });
});

describe('linkedNote', () => {
  it('counts linked users who stop matching', () => {
    expect(linkedNote(3, ['Issuer URL'])).toBe('3 linked users won’t match if the Issuer URL changes: they would have to be linked again.');
    expect(linkedNote(1, ['Issuer URL', 'Client ID'])).toMatch(/^1 linked user won’t match if these settings \(Issuer URL, Client ID\) change:/);
    expect(linkedNote(0, ['Issuer URL'])).toBeNull();
    expect(linkedNote(2, [])).toBeNull();
  });
});
