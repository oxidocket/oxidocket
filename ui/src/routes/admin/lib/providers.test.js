import { describe, expect, it } from 'vitest';
import { fieldsFor, providerBody, providerForm, SECRET_FOR } from './providers.js';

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
    expect(f).toMatchObject({ kind: 'ldap', name: '', enabled: true, position: '0' });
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
