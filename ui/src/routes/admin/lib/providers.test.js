// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { carryTest, enableWarning, fieldsFor, lastTest, providerBody, providerForm, rememberTest, SECRET_FOR, secretReentry } from './providers.js';

const oidc = {
  id: 'p1',
  kind: 'oidc',
  name: 'Keycloak',
  enabled: true,
  position: 2,
  config: { issuer_url: 'https://id.example/realms/acme', client_id: 'oxidocket', scopes: ['openid', 'email'], id_token_signing_algs: ['RS256'], mapping: { email: 'email', admin_groups: ['admins', 'ops'], auto_create: false } },
  secrets_set: ['client_secret'],
};

describe('providerForm / providerBody', () => {
  it('starts a new provider from the kind’s defaults, with no secrets', () => {
    const f = providerForm(null, 'ldap');
    // Off until it has been tested.
    expect(f).toMatchObject({ kind: 'ldap', name: '', enabled: false, position: '0' });
    expect(f.config.user_filter).toBe('(&(objectClass=person)(uid={username}))');
    expect(f.config.timeout_seconds).toBe('10');
    expect(f.mapping.auto_create).toBe(true);
    expect(f.secrets).toEqual({ bind_password: { mode: 'keep', value: '' } });
  });

  it('round-trips a stored provider, sending the whole config and no unchanged secret', () => {
    const f = providerForm(oidc);
    expect(f.config.scopes).toBe('openid\nemail');
    expect(f.mapping.admin_groups).toBe('admins\nops');
    expect(f.secretsSet).toEqual(['client_secret']);
    const body = providerBody(f, { create: false });
    expect(body).toEqual({
      name: 'Keycloak',
      enabled: true,
      position: 2,
      config: { issuer_url: 'https://id.example/realms/acme', client_id: 'oxidocket', scopes: ['openid', 'email'], id_token_signing_algs: ['RS256'], mapping: { email: 'email', admin_groups: ['admins', 'ops'], auto_create: false } },
    });
  });

  it('sends a replaced secret as a string and a cleared one as null', () => {
    const f = providerForm(oidc);
    f.secrets.client_secret = { mode: 'replace', value: '  s3cret ' };
    expect(providerBody(f, { create: false }).secrets).toEqual({ client_secret: 's3cret' });
    f.secrets.client_secret = { mode: 'clear', value: '' };
    expect(providerBody(f, { create: false }).secrets).toEqual({ client_secret: null });
  });

  it('includes the kind and any typed secrets on create, leaving out empty optional fields', () => {
    const f = providerForm(null, 'ldap');
    f.name = ' Corporate AD ';
    f.config.url = 'ldaps://ad.example:636';
    f.config.user_base_dn = 'ou=people,dc=example,dc=org';
    f.config.bind_dn = '';
    f.secrets.bind_password = { mode: 'replace', value: 'pw' };
    const body = providerBody(f, { create: true });
    expect(body.kind).toBe('ldap');
    expect(body.enabled).toBe(false);
    expect(body).not.toHaveProperty('id');
    expect(providerBody({ ...f, id: 'chosen' }, { create: true }).id).toBe('chosen');
    expect(providerBody({ ...f, id: 'chosen' }, { create: false })).not.toHaveProperty('id');
    expect(body.name).toBe('Corporate AD');
    expect(body.secrets).toEqual({ bind_password: 'pw' });
    expect(body.config).not.toHaveProperty('bind_dn');
    expect(body.config.timeout_seconds).toBe(10);
    expect(body.config.starttls).toBe(false);
    expect(body.config.mapping).toEqual({ admin_groups: [], auto_create: true });
  });

  it('keeps config keys the form doesn’t know, and drops known ones that were cleared', () => {
    const stored = { ...oidc, config: { ...oidc.config, future_option: { a: 1 }, mapping: { ...oidc.config.mapping, future_map: 'x', email: 'mail' } } };
    const f = providerForm(stored);
    f.mapping.email = '';
    f.config.client_id = 'web';
    const { config } = providerBody(f, { create: false, base: stored.config });
    expect(config.future_option).toEqual({ a: 1 });
    expect(config.mapping.future_map).toBe('x');
    expect(config.mapping).not.toHaveProperty('email');
    expect(config.client_id).toBe('web');
  });

  it('knows each kind’s fields and secret', () => {
    expect(fieldsFor('saml').map((f) => f.key)).toContain('idp_certificate');
    expect(SECRET_FOR).toEqual({ ldap: 'bind_password', oidc: 'client_secret', saml: 'sp_private_key' });
  });
});

describe('test results', () => {
  const p = { id: 'p1', updated_at: '2026-01-01T00:00:00Z' };
  function memory() {
    const data = {};
    return { getItem: (k) => data[k] ?? null, setItem: (k, v) => (data[k] = v) };
  }

  it('remembers a result for the provider version it was run against', () => {
    const storage = memory();
    const tests = rememberTest({}, p, { ok: false, message: 'Couldn’t reach it.', detail: 'tcp' }, storage);
    expect(lastTest(tests, p)).toMatchObject({ ok: false, message: 'Couldn’t reach it.', detail: 'tcp', version: p.updated_at });
    expect(JSON.parse(storage.getItem('oxidocket.admin.providerTests')).p1.ok).toBe(false);
    // An edit makes it stale.
    expect(lastTest(tests, { ...p, updated_at: '2026-02-01T00:00:00Z' })).toBeNull();
  });

it('keeps a failed result visible after the provider is turned on anyway', () => {
  const storage = memory();
  const tests = rememberTest({}, p, { ok: false, message: 'Couldn’t reach it.' }, storage);
  const on = { ...p, enabled: true, updated_at: '2026-01-02T00:00:00Z' };
  const carried = carryTest(tests, p, on, storage);
  expect(lastTest(carried, on)).toMatchObject({ ok: false, message: 'Couldn’t reach it.', at: tests.p1.at });
  expect(JSON.parse(storage.getItem('oxidocket.admin.providerTests')).p1.version).toBe(on.updated_at);
  // Nothing current to carry: unchanged.
  const stale = { ...p, updated_at: 'older' };
  expect(carryTest(tests, stale, on, storage)).toBe(tests);
});

it('survives blocked storage', () => {
    const blocked = { getItem: () => { throw new Error('no'); }, setItem: () => { throw new Error('no'); } };
    expect(lastTest(rememberTest({}, p, { ok: true, message: 'ok' }, blocked), p).ok).toBe(true);
  });

  it('warns before enabling an untested or failing provider', () => {
    expect(enableWarning(null)).toMatch(/hasn’t been tested/);
    expect(enableWarning({ ok: false, message: 'Couldn’t reach it.' })).toBe('Its last test failed, so people may not be able to sign on with it.');
    expect(enableWarning({ ok: true, message: 'fine' })).toBeNull();
  });
});

describe('secretReentry', () => {
  it('asks for the secret again when its destination changes', () => {
    const f = providerForm(oidc);
    expect(secretReentry(oidc, providerBody(f, { create: false, base: oidc.config }))).toBeNull();
    f.config.issuer_url = 'https://evil.example/realms/acme';
    const body = providerBody(f, { create: false, base: oidc.config });
    expect(secretReentry(oidc, body)).toEqual({ 'secrets.client_secret': ['must be re-entered because Issuer URL changed'] });
    // Typed again, or nothing stored: fine.
    f.secrets.client_secret = { mode: 'replace', value: 's' };
    expect(secretReentry(oidc, providerBody(f, { create: false, base: oidc.config }))).toBeNull();
    expect(secretReentry({ ...oidc, secrets_set: [] }, body)).toBeNull();
  });
});
