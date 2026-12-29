// SPDX-License-Identifier: MPL-2.0

// OpenAPI component schemas for the wave-1 contracts (CONTRACTS.md). Used by
// the mock to describe itself in /openapi.json.

const str = { type: 'string' };
const uuid = { type: 'string', format: 'uuid' };
const time = { type: 'string', format: 'date-time' };
const nullable = (s) => ({ ...s, type: [s.type, 'null'] });
const ref = (name) => ({ $ref: `#/components/schemas/${name}` });
const obj = (properties, required = Object.keys(properties)) => ({ type: 'object', required, properties });

export const schemas = {
  User: obj({
    id: uuid,
    username: { ...str, example: 'ada' },
    email: { type: 'string', format: 'email' },
    display_name: { ...str, example: 'Ada Lovelace' },
    avatar_url: nullable({ type: 'string', format: 'uri' }),
    is_admin: { type: 'boolean' },
    is_active: { type: 'boolean' },
    auth_source: { type: 'string', enum: ['local', 'ldap', 'oidc', 'saml'] },
    created_at: time,
    last_login_at: nullable(time),
  }),
  Me: { allOf: [ref('User'), obj({ preferences: ref('Preferences') })] },
  UserRef: obj({ id: uuid, username: str, display_name: str, avatar_url: nullable(str) }),
  Preferences: {
    type: 'object',
    required: ['theme'],
    properties: { theme: { type: 'string', enum: ['dark', 'light', 'system'] } },
    additionalProperties: true,
  },
  LoginRequest: obj({ username: { ...str, example: 'ada' }, password: { ...str, format: 'password', example: 'oxidocket' } }),
  LoginResponse: obj({ user: ref('User') }),
  InvitationToken: obj({ token: str }),
  OpenInvitation: obj({ email: { type: 'string', format: 'email' }, expires_at: { type: 'string', format: 'date-time' }, password_min_length: { type: 'integer' } }),
  AcceptInvitation: obj({ token: str, username: str, password: { ...str, format: 'password' }, display_name: nullable(str) }, ['token', 'username', 'password']),
  UpdateMe: obj({ display_name: str, email: { type: 'string', format: 'email' }, avatar_url: nullable(str) }, []),
  ChangePassword: obj({ current_password: { ...str, format: 'password' }, new_password: { ...str, format: 'password', minLength: 12 }, revoke_tokens: { type: 'boolean', default: false } }, ['current_password', 'new_password']),
  AuthProvider: obj({ id: str, kind: { type: 'string', enum: ['local', 'ldap', 'oidc', 'saml'] }, name: str, login_url: nullable(str) }, ['id', 'kind', 'name']),
  ApiToken: obj({
    id: uuid,
    name: { ...str, example: 'CI pipeline' },
    token_prefix: { ...str, example: 'odk_3fA9' },
    scopes: { type: 'array', items: { type: 'string', enum: ['read', 'write', 'admin'] } },
    created_at: time,
    last_used_at: nullable(time),
    expires_at: nullable(time),
  }),
  NewApiToken: obj({ name: { ...str, example: 'CI pipeline' }, scopes: { type: 'array', items: { type: 'string', enum: ['read', 'write', 'admin'] }, example: ['read'] }, expires_at: nullable(time) }, ['name', 'scopes']),
  UpdateApiToken: obj({ expires_at: nullable(time) }, []),
  TokenPolicy: obj({ max_lifetime_days: nullable({ type: 'integer' }) }),
  TokenPolicyPreview: obj({ max_lifetime_days: { type: 'integer' }, tokens: { type: 'integer' }, owners: { type: 'integer' } }),
  CreatedApiToken: { allOf: [ref('ApiToken'), obj({ token: { ...str, description: 'Plaintext token. Shown once.' } })] },
  Session: obj({ id: str, created_at: time, last_seen_at: time, expires_at: time, user_agent: nullable(str), ip: nullable(str), current: { type: 'boolean' } }),
  Attachment: obj({
    id: uuid, project_id: uuid, name: str, media_type: { ...str, description: 'Found from the content.' }, size_bytes: { type: 'integer' }, sha256: str,
    inline: { type: 'boolean', description: 'An image that browsers may show.' }, content_url: str, uploaded_by: { oneOf: [ref('UserRef'), { type: 'null' }] }, created_at: time,
  }),
  Preview: obj({
    state: { type: 'string', enum: ['none', 'no_converter', 'too_large', 'available', 'waiting', 'converting', 'ready', 'failed'] },
    reason: nullable({ ...str, enum: ['unreadable', 'timeout', 'out_of_memory', 'result_too_large', 'unavailable'] }),
    content_url: nullable(str), size_bytes: nullable({ type: 'integer' }), truncated: { type: 'boolean' }, incomplete: { type: 'boolean' }, retry_at: nullable(time),
  }),
  UnusedAttachment: obj({ id: uuid, size_bytes: { type: 'integer' }, uploaded_by: { oneOf: [ref('UserRef'), { type: 'null' }] }, created_at: time }),
  UnusedAttachmentPage: obj({ items: { type: 'array', items: ref('UnusedAttachment') }, next_cursor: nullable(str) }),
  AttachmentUsage: obj({ files: { type: 'integer' }, bytes: { type: 'integer' }, max_bytes: { type: 'integer' }, max_file_bytes: { type: 'integer' } }),
  Project: obj({
    id: uuid,
    key: { ...str, example: 'OXI' },
    name: { ...str, example: 'OxiDocket' },
    description: nullable(str),
    lead: { oneOf: [ref('UserRef'), { type: 'null' }] },
    visibility: { type: 'string', enum: ['private', 'internal'] },
    color: nullable({ ...str, example: '#3fb889' }),
    icon: nullable(str),
    is_archived: { type: 'boolean' },
    tickets_enabled: { type: 'boolean' },
    pages_enabled: { type: 'boolean' },
    tickets_public: { type: 'boolean' },
    pages_public: { type: 'boolean' },
    created_at: time,
    updated_at: time,
    my_role: nullable({ type: 'string', enum: ['viewer', 'member', 'admin'] }),
  }),
  NewProject: obj(
    {
      key: { ...str, pattern: '^[A-Z][A-Z0-9]{1,9}$' },
      name: str,
      description: nullable(str),
      visibility: { type: 'string', enum: ['private', 'internal'], default: 'private' },
      color: nullable(str),
      tickets_enabled: { type: 'boolean', default: true },
      pages_enabled: { type: 'boolean', default: true },
    },
    ['key', 'name'],
  ),
  ProjectPatch: obj({ name: str, description: nullable(str), visibility: { type: 'string', enum: ['private', 'internal'] }, color: nullable(str), is_archived: { type: 'boolean' }, tickets_enabled: { type: 'boolean' }, pages_enabled: { type: 'boolean' }, tickets_public: { type: 'boolean' }, pages_public: { type: 'boolean' } }, []),
  ProjectPage: obj({ items: { type: 'array', items: ref('Project') }, next_cursor: nullable(str) }),
  UserPage: obj({ items: { type: 'array', items: ref('User') }, next_cursor: nullable(str) }),
};

export { ref };
