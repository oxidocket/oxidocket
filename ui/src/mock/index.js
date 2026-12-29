// SPDX-License-Identifier: MPL-2.0

// Dev-only mock of the wave-1 API contracts (CONTRACTS.md), so the UI can be
// built and demoed before the identity, SSO and work APIs land. Loaded only
// when `import.meta.env.DEV && VITE_MOCK === '1'` (see main.js).
//
// Scenarios: append `?mock=<name>` once (it sticks for the tab):
//   default | empty (no projects) | no-sso (/auth/providers 404s)
//   | slow (1.5s latency) | down (server unreachable) | reset (reseed data)
//
// Sign in as ada / oxidocket (admin) or any seeded user with the same password.
// Another administrator's change, from the console:
//   oxidocketMock.saveSettings({ max_token_lifetime_days: 30, existing_tokens: { action: 'keep' } })
// The next token write answers 503, as when the settings are being changed:
//   oxidocketMock.overload()
// Accept an invitation at /invite#<anything>; /invite#expired is refused.

import { compile } from '../lib/router.js';
import { BASE } from '../lib/api.js';
import { reasonPhrase } from '../lib/http.js';
import { pageRoutes } from './pages.js';
import { spaceAsProject, spaceRoutes } from './spaces.js';
import { schemas, ref } from './schemas.js';
import { id, load, publicUser, resetDb, save, userRef } from './db.js';

const SCENARIO_KEY = 'oxidocket.mock.scenario';

/** The open event streams. Only changes of the settings, of tokens, of pages and of previews are published. */
const streams = new Set();
const sse = (event, data) => new TextEncoder().encode(`event: ${event}\ndata: ${JSON.stringify(data)}\n\n`);
const publish = (topic, kind, data) => {
  const event = sse(kind, { id: id(), topic, kind, data });
  streams.forEach((s) => s.enqueue(event));
};
/** Tell the owners of tokens that something changed. */
const tellOwners = (owners, kind) => new Set(owners).forEach((user) => publish(`user:${user}`, kind, {}));
function eventStream(signal) {
  let stream;
  const body = new ReadableStream({
    start(controller) {
      stream = controller;
      streams.add(stream);
      stream.enqueue(sse('ready', {}));
      signal?.addEventListener('abort', () => streams.delete(stream) && stream.error(signal.reason));
    },
    cancel: () => void streams.delete(stream),
  });
  return new Response(body, { headers: { 'content-type': 'text/event-stream' } });
}

class Problem extends Error {
  constructor(status, title, detail, errors, more = {}) {
    super(detail ?? title);
    this.body = { type: 'about:blank', title, status, detail, ...(errors ? { errors } : {}), ...more };
  }
}
const invalid = (errors) => new Problem(422, 'Validation failed', 'Some fields need attention.', errors);
const notFound = () => new Problem(404, 'Not Found', 'The resource does not exist or you do not have access to it.');

function scenario() {
  const url = new URL(location.href);
  const requested = url.searchParams.get('mock');
  if (requested) {
    sessionStorage.setItem(SCENARIO_KEY, requested === 'reset' ? 'default' : requested);
    if (requested === 'reset') resetDb();
    url.searchParams.delete('mock');
    history.replaceState(null, '', url.pathname + url.search + url.hash);
  }
  return sessionStorage.getItem(SCENARIO_KEY) ?? 'default';
}

const spaces = spaceRoutes({ Problem, invalid, notFound, adminOnly: (user) => adminOnly(user), publish });

/**
 * Route table. `body`/`response` name schemas for the generated OpenAPI doc.
 * @type {Array<{ method: string, path: string, tag: string, op: string, summary: string, public?: boolean,
 *   body?: string, binary?: boolean, response?: string, status?: number, query?: string[], etag?: (result: any) => string,
 *   handler: (ctx: any) => any }>}
 */
const routes = [
  // ---- auth
  {
    method: 'GET', path: '/auth/providers', tag: 'auth', op: 'listAuthProviders', summary: 'Sign-on methods offered on the sign-on screen. Public.', public: true, response: 'AuthProvider[]',
    handler: ({ mode, fallback }) => {
      if (mode === 'no-sso') throw notFound();
      // With a real identity server, only local sign-in actually works.
      if (fallback) return [{ id: 'local', kind: 'local', name: 'OxiDocket account' }];
      return [
        { id: 'local', kind: 'local', name: 'OxiDocket account' },
        { id: 'corp-ldap', kind: 'ldap', name: 'Corporate directory' },
        { id: 'keycloak', kind: 'oidc', name: 'Company SSO', login_url: '/?mock_sso=keycloak' },
        { id: 'okta-saml', kind: 'saml', name: 'Okta (SAML)', login_url: '/?mock_sso=okta-saml' },
      ];
    },
  },
  {
    method: 'POST', path: '/auth/login', tag: 'auth', op: 'login', summary: 'Sign on with a username or email and password. Rate limited.', public: true, body: 'LoginRequest', response: 'LoginResponse',
    handler: ({ db, body }) => passwordLogin(db, body),
  },
  {
    method: 'POST', path: '/auth/ldap/{id}/login', tag: 'auth', op: 'ldapLogin', summary: 'Sign on against an LDAP directory.', public: true, body: 'LoginRequest', response: 'LoginResponse',
    handler: ({ db, body }) => passwordLogin(db, body),
  },
  {
    method: 'POST', path: '/auth/logout', tag: 'auth', op: 'logout', summary: 'Sign out and clear the session cookie.', public: true, status: 204,
    handler: ({ db }) => {
      db.currentUser = null;
    },
  },
  {
    method: 'POST', path: '/auth/invitations/lookup', tag: 'auth', op: 'lookUpInvitation', summary: 'Look up an invitation by the token of its link. Public.', public: true, body: 'InvitationToken', response: 'OpenInvitation',
    handler: ({ body }) => ({ email: invitedAs(body), expires_at: new Date(Date.now() + 7 * 864e5).toISOString(), password_min_length: 10 }),
  },
  {
    method: 'POST', path: '/auth/invitations/accept', tag: 'auth', op: 'acceptInvitation', summary: 'Accept an invitation: create the account and sign on.', public: true, body: 'AcceptInvitation', response: 'LoginResponse', status: 201,
    handler: ({ db, body }) => {
      const email = invitedAs(body);
      const username = String(body.username ?? '').trim();
      if (db.users.some((u) => u.username === username.toLowerCase())) throw invalid({ username: ['is already taken'] });
      const at = new Date().toISOString();
      const user = {
        id: id(), username, email, display_name: body.display_name || username, avatar_url: null, is_admin: false, is_active: true,
        auth_source: 'local', created_at: at, last_login_at: at, password: body.password,
      };
      db.users.push(user);
      db.currentUser = user.id;
      return { user: publicUser(user) };
    },
  },
  // ---- me
  {
    method: 'GET', path: '/auth/session', tag: 'auth', op: 'getSession', summary: 'Whether this browser is signed on, and as whom. Public.', public: true,
    handler: ({ db }) => {
      const user = db.users.find((u) => u.id === db.currentUser);
      return user ? { signed_in: true, me: me(db, user) } : { signed_in: false };
    },
  },
  { method: 'GET', path: '/me', tag: 'me', op: 'getMe', summary: 'The signed-on user and their preferences.', response: 'Me', handler: ({ db, user }) => me(db, user) },
  {
    method: 'PATCH', path: '/me', tag: 'me', op: 'updateMe', summary: 'Update your display name, email or avatar.', body: 'UpdateMe', response: 'Me',
    handler: ({ db, user, body }) => {
      const errors = {};
      if (body.display_name !== undefined && !String(body.display_name).trim()) errors.display_name = ['Enter a display name.'];
      if (body.display_name?.length > 100) errors.display_name = ['Use 100 characters or fewer.'];
      if (body.email !== undefined && !/^[^@\s]+@[^@\s]+\.[^@\s]+$/.test(body.email)) errors.email = ['Enter a valid email address.'];
      if (Object.keys(errors).length) throw invalid(errors);
      for (const k of ['display_name', 'email', 'avatar_url']) if (body[k] !== undefined) user[k] = typeof body[k] === 'string' ? body[k].trim() : body[k];
      return me(db, user);
    },
  },
  { method: 'GET', path: '/me/preferences', tag: 'me', op: 'getPreferences', summary: 'Your UI preferences.', response: 'Preferences', handler: ({ db, user }) => prefs(db, user) },
  {
    method: 'PUT', path: '/me/preferences', tag: 'me', op: 'putPreferences', summary: 'Replace your UI preferences.', body: 'Preferences', response: 'Preferences',
    handler: ({ db, user, body }) => {
      if (!['dark', 'light', 'system'].includes(body?.theme)) throw invalid({ theme: ['Choose dark, light or system.'] });
      db.prefs[user.id] = body;
      return body;
    },
  },
  {
    method: 'POST', path: '/me/password', tag: 'me', op: 'changePassword', summary: 'Change your password. Signs out your other sessions.', body: 'ChangePassword', status: 204,
    handler: ({ db, user, body }) => {
      const errors = {};
      if (body.current_password !== user.password) errors.current_password = ['is incorrect'];
      if ((body.new_password ?? '').length < 12) errors.new_password = ['Use at least 12 characters.'];
      if (Object.keys(errors).length) throw invalid(errors);
      user.password = body.new_password;
      db.sessions = db.sessions.filter((s) => s.user_id !== user.id || s.current);
      if (body.revoke_tokens) db.tokens = db.tokens.filter((t) => t.user_id !== user.id);
    },
  },
  { method: 'GET', path: '/me/tokens', tag: 'tokens', op: 'listTokens', summary: 'Your personal access tokens.', response: 'ApiToken[]', handler: ({ db, user }) => db.tokens.filter((t) => t.user_id === user.id).map(stripOwner) },
  {
    method: 'POST', path: '/me/tokens', tag: 'tokens', op: 'createToken', summary: 'Create a personal access token. The plaintext token is returned once.', body: 'NewApiToken', response: 'CreatedApiToken', status: 201,
    handler: ({ db, user, body }) => {
      const errors = {};
      if (!body.name?.trim()) errors.name = ['Give the token a name so you can recognize it later.'];
      if (!Array.isArray(body.scopes) || !body.scopes.length || body.scopes.some((s) => !['read', 'write', 'admin'].includes(s))) errors.scopes = ['Choose at least one scope.'];
      if (body.scopes?.includes('admin') && !user.is_admin) errors.scopes = ['Only administrators can create admin tokens.'];
      const at = Date.now();
      const expires_at = expiryFor(db, { created_at: at, expires_at: at }, body.expires_at ?? null, at, errors);
      if (Object.keys(errors).length) throw invalid(errors);
      const secret = Array.from(crypto.getRandomValues(new Uint8Array(24)), (b) => 'ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789'[b % 57]).join('');
      const token = { id: id(), user_id: user.id, name: body.name.trim(), token_prefix: `odk_${secret.slice(0, 4)}`, scopes: body.scopes, created_at: new Date(at).toISOString(), last_used_at: null, expires_at };
      db.tokens.push(token);
      return { ...stripOwner(token), token: `odk_${secret}` };
    },
  },
  {
    method: 'DELETE', path: '/me/tokens', tag: 'tokens', op: 'revokeAllTokens', summary: 'Revoke all of your tokens. Browser sessions only.', status: 204,
    handler: ({ db, user }) => {
      db.tokens = db.tokens.filter((t) => t.user_id !== user.id);
      tellOwners([user.id], 'token.revoked');
    },
  },
  {
    method: 'DELETE', path: '/me/tokens/{id}', tag: 'tokens', op: 'revokeToken', summary: 'Revoke a personal access token.', status: 204,
    handler: ({ db, user, params }) => {
      const before = db.tokens.length;
      db.tokens = db.tokens.filter((t) => !(t.id === params.id && t.user_id === user.id));
      if (db.tokens.length === before) throw notFound();
      tellOwners([user.id], 'token.revoked');
    },
  },
  {
    method: 'PATCH', path: '/me/tokens/{id}', tag: 'tokens', op: 'updateToken', summary: 'Change when a personal access token expires. Browser sessions only.', body: 'UpdateApiToken', response: 'ApiToken',
    handler: ({ db, user, params, body }) => {
      const token = db.tokens.find((t) => t.id === params.id && t.user_id === user.id);
      if (!token) throw notFound();
      const now = Date.now();
      if (token.expires_at && Date.parse(token.expires_at) <= now) throw new Problem(409, 'Conflict', 'this token has expired and cannot be used again; create a new one', undefined, { type: 'token_expired' });
      if (!('expires_at' in body)) return stripOwner(token);
      const errors = {};
      const expires_at = expiryFor(db, token, body.expires_at, now, errors);
      if (Object.keys(errors).length) throw invalid(errors);
      if (expires_at !== token.expires_at) tellOwners([user.id], 'token.updated');
      token.expires_at = expires_at;
      return stripOwner(token);
    },
  },
  { method: 'GET', path: '/me/token-policy', tag: 'tokens', op: 'getTokenPolicy', summary: 'The rules for the expiry of your API tokens.', response: 'TokenPolicy', handler: ({ db }) => ({ max_lifetime_days: db.settings.max_token_lifetime_days }) },
  // Provisional: not yet in CONTRACTS.md (proposed to the identity team).
  { method: 'GET', path: '/me/sessions', tag: 'me', op: 'listSessions', summary: 'Your active sign-on sessions (provisional contract).', response: 'Session[]', handler: ({ db, user }) => db.sessions.filter((s) => s.user_id === user.id).map(stripOwner) },
  {
    method: 'DELETE', path: '/me/sessions/{id}', tag: 'me', op: 'revokeSession', summary: 'Sign out one of your sessions (provisional contract).', status: 204,
    handler: ({ db, user, params }) => {
      const s = db.sessions.find((x) => x.id === params.id && x.user_id === user.id);
      if (!s) throw notFound();
      if (s.current) throw new Problem(409, 'Conflict', 'Use Sign out to end the session you are using.');
      db.sessions = db.sessions.filter((x) => x !== s);
    },
  },
  // ---- users
  {
    method: 'GET', path: '/users', tag: 'users', op: 'listUsers', summary: 'Search users (includes deactivated ones unless is_active=true).', response: 'UserPage', query: ['q', 'is_active', 'limit', 'cursor'],
    handler: ({ db, query }) => {
      const q = (query.q ?? '').toLowerCase();
      const active = query.is_active === undefined ? null : query.is_active === 'true';
      return { items: db.users.filter((u) => (!q || `${u.username} ${u.display_name} ${u.email}`.toLowerCase().includes(q)) && (active === null || u.is_active === active)).map(publicUser), next_cursor: null };
    },
  },
  // ---- projects
  { method: 'GET', path: '/projects', tag: 'projects', op: 'listProjects', summary: 'Projects you can see.', response: 'ProjectPage', query: ['limit', 'cursor'], handler: ({ db }) => ({ items: [...db.projects].sort((a, b) => a.name.localeCompare(b.name)), next_cursor: null }) },
  {
    method: 'POST', path: '/projects', tag: 'projects', op: 'createProject', summary: 'Create a project. You become its admin.', body: 'NewProject', response: 'Project', status: 201,
    handler: ({ db, user, body }) => {
      const errors = {};
      const key = (body.key ?? '').trim();
      if (!/^[A-Z][A-Z0-9]{1,9}$/.test(key)) errors.key = ['Use 2–10 capital letters or digits, starting with a letter.'];
      else if (db.projects.some((p) => p.key === key)) errors.key = ['is already in use'];
      if (!body.name?.trim()) errors.name = ['Enter a project name.'];
      Object.assign(errors, areaErrors(body, {}));
      if (Object.keys(errors).length) throw invalid(errors);
      const at = new Date().toISOString();
      const p = { id: id(), key, name: body.name.trim(), description: body.description?.trim() ?? '', lead: userRef(user), visibility: body.visibility ?? 'private', color: body.color ?? null, icon: null, is_archived: false, tickets_enabled: body.tickets_enabled ?? true, pages_enabled: body.pages_enabled ?? true, tickets_public: false, pages_public: false, created_at: at, updated_at: at, my_role: 'admin' };
      db.projects.push(p);
      return p;
    },
  },
  {
    method: 'GET', path: '/projects/{key}/members', tag: 'projects', op: 'listProjectMembers', summary: 'List project members.',
    handler: ({ db, user, params }) => {
      const p = findProject(db, params.key);
      if (p.space) return spaces.membersOf(db, user, p.id);
      return db.users.map((u) => ({ user: userRef(u), role: u.id === user.id ? p.my_role : 'member' }));
    },
  },
  // The mock has no issues: these are what a project screen asks for first.
  { method: 'GET', path: '/projects/{key}/workflow', tag: 'workflows', op: 'getWorkflow', summary: 'The workflow of a project.', handler: ({ db, params }) => (ticketsOf(db, params.key), { statuses: [], transitions: [], restricted: false }) },
  { method: 'GET', path: '/projects/{key}/issue-types', tag: 'issue-types', op: 'listIssueTypes', summary: 'The issue types of a project.', handler: ({ db, params }) => (ticketsOf(db, params.key), []) },
  { method: 'GET', path: '/projects/{key}/boards', tag: 'boards', op: 'listBoards', summary: 'The boards of a project.', handler: ({ db, params }) => (ticketsOf(db, params.key), []) },
  { method: 'GET', path: '/projects/{key}', tag: 'projects', op: 'getProject', summary: 'A project by key or id.', response: 'Project', handler: ({ db, params }) => findProject(db, params.key) },
  // ---- attachments: who refers to a file is not simulated, so all of them are unused, everyone signed on can read them, and none moves with a page
  {
    method: 'POST', path: '/projects/{key}/attachments', tag: 'attachments', op: 'uploadAttachment', summary: 'Upload a file. The body is the file; its name is in Content-Disposition or ?name=.', response: 'Attachment', status: 201, query: ['name'], binary: true,
    handler: async ({ db, user, params, query, headers, body }) => {
      const project = findProject(db, params.key);
      const sent = new Headers(headers).get('content-disposition') ?? '';
      const encoded = /filename\*=UTF-8''([^;]+)/i.exec(sent)?.[1];
      const name = query.name ?? (encoded ? decodeURIComponent(encoded) : /filename="?([^";]+)/i.exec(sent)?.[1]);
      if (!name) throw invalid({ name: ['is required, in Content-Disposition or as ?name='] });
      const bytes = new Uint8Array(await new Response(body).arrayBuffer());
      if (!bytes.length) throw invalid({ file: ['is empty'] });
      const usage = attachmentUsage(db, project);
      if (bytes.length > usage.max_file_bytes) throw new Problem(413, 'Payload Too Large', `the file is larger than the limit of ${db.settings.max_attachment_mib} MiB`, undefined, { type: 'payload_too_large' });
      if (usage.bytes + bytes.length > usage.max_bytes) throw new Problem(409, 'Conflict', 'The project has no room for this file.', undefined, { type: 'attachment_quota_exceeded' });
      const unused = db.attachments.filter((a) => a.project_id === project.id && a.uploaded_by.id === user.id).reduce((sum, a) => sum + a.size_bytes, bytes.length);
      if (unused > 10 * usage.max_file_bytes) throw new Problem(409, 'Conflict', 'Your files in this project that no text has used yet would take too much space.', undefined, { type: 'unused_quota_exceeded' });
      const media_type = mediaType(bytes);
      const file = {
        id: id(), project_id: project.id, name, media_type, size_bytes: bytes.length,
        sha256: [...new Uint8Array(await crypto.subtle.digest('SHA-256', bytes))].map((b) => b.toString(16).padStart(2, '0')).join(''),
        inline: media_type.startsWith('image/'), uploaded_by: userRef(user), created_at: new Date().toISOString(),
      };
      file.content_url = `${BASE}/attachments/${file.id}/content`;
      db.attachments.push(file);
      contents.set(file.id, bytes);
      return file;
    },
  },
  { method: 'GET', path: '/projects/{key}/attachments/usage', tag: 'attachments', op: 'getAttachmentUsage', summary: "The space a project's attachments take, and the limits.", response: 'AttachmentUsage', handler: ({ db, params }) => attachmentUsage(db, findProject(db, params.key)) },
  {
    method: 'GET', path: '/projects/{key}/attachments/unused', tag: 'attachments', op: 'listUnusedAttachments', summary: "The files of a project that no text refers to: yours, or everyone's for project administrators.", response: 'UnusedAttachmentPage', query: ['limit', 'cursor'],
    handler: ({ db, user, params }) => {
      const project = findProject(db, params.key);
      const listed = (a) => a.project_id === project.id && (project.my_role === 'admin' || a.uploaded_by.id === user.id);
      return { items: db.attachments.filter(listed).map(({ id, size_bytes, uploaded_by, created_at }) => ({ id, size_bytes, uploaded_by, created_at })), next_cursor: null };
    },
  },
  { method: 'GET', path: '/attachments/{id}', tag: 'attachments', op: 'getAttachment', summary: 'An attachment without its content.', response: 'Attachment', handler: ({ db, params }) => findAttachment(db, params.id) },
  {
    method: 'GET', path: '/attachments/{id}/content', tag: 'attachments', op: 'getAttachmentContent', summary: 'The content of an attachment. The mock keeps it until the page is reloaded.',
    handler: ({ db, params }) => {
      const file = findAttachment(db, params.id);
      if (!contents.has(file.id)) throw notFound();
      return new Response(contents.get(file.id), { headers: { 'content-type': file.media_type, etag: `"${file.sha256}"` } });
    },
  },
  { method: 'GET', path: '/attachments/{id}/preview', tag: 'attachments', op: 'getAttachmentPreview', summary: 'The preview of an attachment: whether there is a PDF to show, and where.', response: 'Preview', handler: ({ db, params }) => preview(db, findAttachment(db, params.id)) },
  {
    method: 'POST', path: '/attachments/{id}/preview', tag: 'attachments', op: 'requestAttachmentPreview', summary: 'Ask for the preview of an office document. The mock pretends to convert it.', response: 'Preview',
    handler: ({ db, params }) => {
      const file = findAttachment(db, params.id);
      if (preview(db, file).state === 'available') convert(file, ['waiting', 'converting', 'ready']);
      return preview(db, file);
    },
  },
  {
    method: 'GET', path: '/attachments/{id}/preview/content', tag: 'attachments', op: 'getAttachmentPreviewContent', summary: 'The PDF of a converted preview.',
    handler: ({ db, params }) => {
      const file = findAttachment(db, params.id);
      if (preview(db, file).state !== 'ready' || file.media_type === PDF) throw new Problem(404, 'Not Found', 'There is no converted preview of this file.', undefined, { type: 'preview_not_ready' });
      return new Response(PREVIEW, { headers: { 'content-type': PDF, etag: '"preview"' } });
    },
  },
  {
    method: 'DELETE', path: '/attachments/{id}', tag: 'attachments', op: 'deleteAttachment', summary: 'Delete an attachment.', status: 204, query: ['unused_only'],
    handler: ({ db, params }) => {
      const file = findAttachment(db, params.id);
      db.attachments.splice(db.attachments.indexOf(file), 1);
      contents.delete(file.id);
    },
  },
  {
    method: 'PATCH', path: '/projects/{key}', tag: 'projects', op: 'updateProject', summary: 'Update a project. Project admins only.', body: 'ProjectPatch', response: 'Project',
    handler: ({ db, params, body }) => {
      const p = findProject(db, params.key);
      if (p.my_role !== 'admin') throw new Problem(403, 'Forbidden', 'this action requires the Admin role in the project');
      const errors = areaErrors(body, p);
      if (Object.keys(errors).length) throw invalid(errors);
      return Object.assign(p, body, { updated_at: new Date().toISOString() });
    },
  },
  ...spaces.routes,
  ...pageRoutes({ Problem, invalid, notFound, findProject, publish }),
  // ---- admin: the settings, and what a maximum token lifetime affects
  { method: 'GET', path: '/admin/settings', tag: 'admin', op: 'getInstanceSettings', summary: 'Instance settings. Administrators only.', etag: settingsEtag, handler: ({ db, user }) => (adminOnly(user), settingsView(db)) },
  {
    method: 'PATCH', path: '/admin/settings', tag: 'admin', op: 'updateInstanceSettings', summary: 'Change instance settings. Administrators only.', etag: settingsEtag,
    handler: ({ db, user, body, headers }) => {
      adminOnly(user);
      const { existing_tokens: action, ...patch } = body;
      const { settings } = db;
      if (headers['If-Match'] && headers['If-Match'] !== settingsEtag(settings)) {
        throw new Problem(409, 'Conflict', 'The settings were changed meanwhile.', undefined, { type: 'version_conflict', current: settingsView(db) });
      }
      const before = settings.max_token_lifetime_days;
      const max = 'max_token_lifetime_days' in patch ? patch.max_token_lifetime_days : before;
      if (max !== null && ![30, 90, 365].includes(max)) throw invalid({ max_token_lifetime_days: ['must be 30, 90 or 365 (days), or null for no maximum'] });
      if (max !== null && (before === null || max < before) && !action) throw invalid({ existing_tokens: ['is required when the maximum gets shorter'] });
      if (action && max === null) throw invalid({ existing_tokens: ['needs a maximum'] });
      if (action?.action === 'grace' && !(action.days >= 1 && action.days <= 365)) throw invalid({ 'existing_tokens.days': ['must be between 1 and 365'] });
      for (const [key, most] of [['max_attachment_mib', 1024], ['max_project_attachments_mib', 1024 * 1024]]) {
        if (key in patch && !(Number.isInteger(patch[key]) && patch[key] >= 1 && patch[key] <= most)) throw invalid({ [key]: [`must be between 1 and ${most}`] });
      }
      for (const key of ['office_previews_enabled', 'unsafe_previews_enabled']) {
        if (key in patch && typeof patch[key] !== 'boolean') throw invalid({ [key]: ['must be true or false'] });
      }
      const { max_attachment_mib: file, max_project_attachments_mib: space } = { ...settings, ...patch };
      if (file > space) throw invalid('max_attachment_mib' in patch ? { max_attachment_mib: [`must not be more than the space per project (${space})`] } : { max_project_attachments_mib: [`must be at least the size of the largest file (${file})`] });
      const changed = Object.keys(patch).filter((k) => JSON.stringify(patch[k]) !== JSON.stringify(settings[k]));
      if (changed.length) {
        Object.assign(settings, patch, { version: settings.version + 1, updated_at: new Date().toISOString(), updated_by: userRef(user) });
        publish('instance', 'settings.updated', { version: settings.version });
      }
      return { ...settingsView(db), ...(action ? { tokens_changed: endTokens(db, max, action) } : {}) };
    },
  },
  {
    method: 'GET', path: '/admin/token-policy/preview', tag: 'admin', op: 'previewTokenPolicy', summary: 'How many API tokens are over a maximum lifetime. Administrators only.', response: 'TokenPolicyPreview', query: ['max_lifetime_days'],
    handler: ({ db, user, query }) => {
      adminOnly(user);
      const max = Number(query.max_lifetime_days);
      if (![30, 90, 365].includes(max)) throw invalid({ max_lifetime_days: ['must be 30, 90 or 365'] });
      const over = overLimit(db, max);
      return { max_lifetime_days: max, tokens: over.length, owners: new Set(over.map((t) => t.user_id)).size };
    },
  },
];

const adminOnly = (user) => {
  if (!user.is_admin) throw new Problem(403, 'Forbidden', 'Administrators only.');
};
function settingsEtag(s) {
  return `"${s.version}"`;
}
const settingsView = ({ settings: s }) => ({
  ...s,
  effective: {
    signup: { ...(s.signup ?? { mode: 'off', allowed_domains: [] }), enabled: !!s.signup && s.signup.mode !== 'off', source: s.signup ? 'settings' : 'environment' },
    session_ttl_hours: s.session_ttl_hours ?? 336,
    session_ttl_source: s.session_ttl_hours ? 'settings' : 'environment',
    banner_active: !!s.banner && !(Date.parse(s.banner.expires_at) <= Date.now()),
  },
});

// The server's expiry rules (crates/oxidocket/src/auth/token_policy.rs),
// written out here so the screens are tried against them, not against their
// own idea of them.
const DAY = 864e5;
const limitOf = (token, max) => new Date(token.created_at).getTime() + max * DAY;
/** The expiry to store for a token; adds to `errors` when the one asked for is refused. */
function expiryFor(db, token, requested, now, errors) {
  const max = db.settings.max_token_lifetime_days;
  const refuse = (message) => ((errors.expires_at = [message]), null);
  if (requested == null) return max === null ? null : refuse(`is required: API tokens can last at most ${max} days on this instance`);
  const at = Date.parse(requested);
  if (at <= now) return refuse('must be in the future');
  if (max === null) return new Date(at).toISOString();
  const limit = limitOf(token, max);
  if (limit > now && at <= limit + 5 * 60_000) return new Date(Math.min(at, limit)).toISOString();
  if (token.expires_at === null || at <= new Date(token.expires_at).getTime()) return new Date(at).toISOString();
  const latest = new Date(Math.max(limit, new Date(token.expires_at).getTime())).toISOString().replace(/\.\d+/, '');
  return refuse(`must be no later than ${latest}: API tokens can last at most ${max} days from their creation on this instance. Create a new token instead`);
}
const overLimit = (db, max) =>
  db.tokens.filter((t) => t.expires_at === null || (Date.parse(t.expires_at) > Date.now() && Date.parse(t.expires_at) > limitOf(t, max)));
/** Do `existing_tokens` to the tokens over the maximum; returns how many changed. */
function endTokens(db, max, { action, days }) {
  if (action === 'keep') return 0;
  const now = Date.now();
  const changed = overLimit(db, max).filter((t) => {
    const end = action === 'expire_now' ? now : Math.max(limitOf(t, max), now + days * DAY);
    if (t.expires_at !== null && Date.parse(t.expires_at) <= end) return false;
    t.expires_at = new Date(end).toISOString();
    return true;
  });
  tellOwners(changed.map((t) => t.user_id), action === 'expire_now' ? 'token.revoked' : 'token.updated');
  return changed.length;
}

/** The address a mock invitation is for. */
function invitedAs({ token } = {}) {
  if (!token || token === 'expired') throw notFound();
  return 'new.colleague@example.com';
}

function passwordLogin(db, body) {
  if (db.failedLogins >= 5) {
    db.failedLogins = 0;
    throw new Problem(429, 'Too Many Requests', 'Too many sign-on attempts. Wait a minute and try again.');
  }
  const name = (body?.username ?? '').toLowerCase();
  const user = db.users.find((u) => u.username === name || u.email === name);
  if (!user || user.password !== body?.password || !user.is_active) {
    db.failedLogins++;
    throw new Problem(401, 'Unauthorized', 'Incorrect username or password.');
  }
  db.failedLogins = 0;
  db.currentUser = user.id;
  user.last_login_at = new Date().toISOString();
  return { user: publicUser(user) };
}

const prefs = (db, user) => db.prefs[user.id] ?? { theme: 'dark' };
const me = (db, user) => ({ ...publicUser(user), preferences: prefs(db, user) });
const stripOwner = ({ user_id: _u, ...rest }) => rest;
/** As the server: an error on each field that would switch the last area off. */
function areaErrors(body, now) {
  const fields = ['tickets_enabled', 'pages_enabled'];
  if (fields.some((f) => body[f] ?? now[f] ?? true)) return {};
  return Object.fromEntries(fields.filter((f) => body[f] === false).map((f) => [f, ['a project needs issues or pages: leave one of them on']]));
}
function findProject(db, key) {
  const p = db.projects.find((x) => x.key === key || x.id === key) ?? spaceAsProject(db, key);
  if (!p) throw notFound();
  return p;
}

function ticketsOf(db, key) {
  if (!findProject(db, key).tickets_enabled) throw new Problem(404, 'Not Found', 'issues are turned off in this project', undefined, { type: 'tickets_disabled' });
}

/** The bytes of the attachments. Only here: they would not fit in localStorage. */
const contents = new Map();
function findAttachment(db, key) {
  const file = db.attachments.find((a) => a.id === key);
  if (!file) throw notFound();
  return file;
}
const PDF = 'application/pdf';
const OFFICE = { 'word/': 'wordprocessingml.document', 'xl/': 'spreadsheetml.sheet', 'ppt/': 'presentationml.presentation' };
/** What the pretended converter makes of every document: one page. */
const PREVIEW = (() => {
  const text = 'BT /F 24 Tf 72 720 Td (Preview of a document) Tj ET';
  const objects = [
    '<</Type/Catalog/Pages 2 0 R>>', '<</Type/Pages/Kids[3 0 R]/Count 1>>',
    '<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R/Resources<</Font<</F 5 0 R>>>>>>',
    `<</Length ${text.length}>>stream\n${text}\nendstream`, '<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>',
  ];
  let out = '%PDF-1.7\n';
  const starts = objects.map((object, i) => {
    const at = out.length;
    out += `${i + 1} 0 obj${object}endobj\n`;
    return at;
  });
  const list = starts.map((at) => `${String(at).padStart(10, '0')} 00000 n \n`).join('');
  return new TextEncoder().encode(`${out}xref\n0 6\n0000000000 65535 f \n${list}trailer<</Size 6/Root 1 0 R>>\nstartxref\n${out.length}\n%%EOF\n`);
})();
/** The state of each conversion, by file, until the page is reloaded. */
const conversions = new Map();
function convert(file, [state, ...later]) {
  conversions.set(file.id, state);
  publish(`attachment:${file.id}`, 'attachment.preview', { attachment_id: file.id, state, reason: null });
  if (later.length) setTimeout(() => convert(file, later), 600);
}
function preview(db, file) {
  const plain = (state) => ({ state, reason: null, content_url: null, size_bytes: null, truncated: false, incomplete: false, retry_at: null });
  if (file.media_type === PDF) return { ...plain('ready'), content_url: file.content_url, size_bytes: file.size_bytes };
  const unsafe = /spreadsheet|ole-storage|rtf/.test(file.media_type);
  if (!unsafe && !file.media_type.includes('openxmlformats')) return plain('none');
  const { office_previews_enabled: on, unsafe_previews_enabled: all } = db.settings;
  if (!on || (unsafe && !all)) return plain('no_converter');
  const state = conversions.get(file.id) ?? 'available';
  return state === 'ready' ? { ...plain(state), content_url: `${BASE}/attachments/${file.id}/preview/content`, size_bytes: PREVIEW.length } : plain(state);
}
function attachmentUsage(db, project) {
  const files = db.attachments.filter((a) => a.project_id === project.id);
  return { files: files.length, bytes: files.reduce((sum, a) => sum + a.size_bytes, 0), max_bytes: db.settings.max_project_attachments_mib * 2 ** 20, max_file_bytes: db.settings.max_attachment_mib * 2 ** 20 };
}
/** As the server: from the content, never from the name. */
function mediaType(bytes) {
  const head = String.fromCharCode(...bytes.slice(0, 12));
  if (head.startsWith('\x89PNG')) return 'image/png';
  if (head.startsWith('\xFF\xD8\xFF')) return 'image/jpeg';
  if (head.startsWith('GIF8')) return 'image/gif';
  if (/^RIFF.{4}WEBP/s.test(head)) return 'image/webp';
  if (head.startsWith('%PDF-')) return PDF;
  if (head.startsWith('{\\rtf')) return 'application/rtf';
  if (head.startsWith('\xd0\xcf\x11\xe0')) return 'application/x-ole-storage';
  if (head.startsWith('PK\x03\x04')) {
    const text = new TextDecoder('latin1').decode(bytes.slice(0, 2 ** 20));
    const dir = Object.keys(OFFICE).find((d) => text.includes(d));
    return dir ? `application/vnd.openxmlformats-officedocument.${OFFICE[dir]}` : 'application/zip';
  }
  return bytes.includes(0) ? 'application/octet-stream' : 'text/plain';
}

function openapi(base, fallback = false) {
  const paths = { ...(base?.paths ?? {}) };
  const schemaFor = (name) => (name.endsWith('[]') ? { type: 'array', items: ref(name.slice(0, -2)) } : ref(name));
  for (const r of routes) {
    // In fallback mode the real server answers what it implements; document only the rest.
    if (fallback && base?.paths?.[BASE + r.path]?.[r.method.toLowerCase()]) continue;
    const p = (paths[BASE + r.path] ??= {});
    const params = [...r.path.matchAll(/\{(\w+)\}/g)].map(([, name]) => ({ name, in: 'path', required: true, schema: { type: 'string' } }));
    for (const q of r.query ?? []) params.push({ name: q, in: 'query', required: false, schema: { type: q === 'limit' ? 'integer' : 'string' } });
    p[r.method.toLowerCase()] = {
      tags: [r.tag],
      summary: r.summary,
      operationId: r.op,
      ...(params.length ? { parameters: params } : {}),
      ...(r.binary ? { requestBody: { required: true, content: { 'application/octet-stream': {} } } } : {}),
      ...(r.body ? { requestBody: { required: true, content: { 'application/json': { schema: schemaFor(r.body) } } } } : {}),
      responses: {
        [r.status ?? 200]: r.response ? { description: reasonPhrase(r.status ?? 200), content: { 'application/json': { schema: schemaFor(r.response) } } } : { description: reasonPhrase(r.status ?? 200) },
        ...(r.public ? {} : { 401: { description: 'Not signed on', content: { 'application/json': { schema: ref('Problem') } } } }),
      },
      ...(r.public ? { security: [{}] } : {}),
    };
  }
  return {
    ...(base ?? { openapi: '3.1.0', info: { title: 'OxiDocket API', version: '0.1.0' } }),
    info: { ...(base?.info ?? { title: 'OxiDocket API', version: '0.1.0' }), description: `${base?.info?.description ?? ''}\n\n_Served by the development mock: contract endpoints are simulated._`.trim() },
    paths,
    components: { ...(base?.components ?? {}), schemas: { Problem: { type: 'object', properties: { type: { type: 'string' }, title: { type: 'string' }, status: { type: 'integer' }, detail: { type: 'string' }, errors: { type: 'object', additionalProperties: { type: 'array', items: { type: 'string' } } } } }, ...(base?.components?.schemas ?? {}), ...schemas } },
  };
}

const json = (status, body, headers = {}) =>
  new Response(body === undefined || status === 204 ? null : JSON.stringify(body), {
    status,
    headers: { 'content-type': status >= 400 ? 'application/problem+json' : 'application/json', ...headers },
  });

/** Matchers for every operation the real server documents. */
async function realOperations(realFetch) {
  try {
    const res = await realFetch(`${BASE}/openapi.json`);
    if (!res.ok) return { doc: null, ops: [] };
    const doc = await res.json();
    const ops = Object.entries(doc.paths ?? {}).flatMap(([p, item]) =>
      Object.keys(item).map((method) => ({ method: method.toUpperCase(), ...compile(p.slice(BASE.length).replace(/\{(\w+)\}/g, ":$1")) })),
    );
    return { doc, ops };
  } catch {
    return { doc: null, ops: [] };
  }
}

/**
 * @param {{ fallback?: boolean }} [opts] `fallback`: pass through every
 *   operation the real server implements and simulate only the rest, acting
 *   as the really signed-in user.
 */
export async function installMock({ fallback = false } = {}) {
  const mode = scenario();
  const db = load(mode);
  const realFetch = window.fetch.bind(window);
  const matchers = routes.map((r) => ({ r, ...compile(r.path.replace(/\{(\w+)\}/g, ':$1')) }));
  let baseDoc = null;
  const real = fallback ? await realOperations(realFetch) : { doc: null, ops: [] };
  if (fallback) baseDoc = real.doc;
  const isReal = (method, path) => real.ops.some((o) => o.method === method && o.regex.test(path));

  // Fallback mode: the signed-in user comes from the real /me (cached briefly).
  let me = { at: 0, user: null };
  async function realUser() {
    if (Date.now() - me.at < 5000) return me.user;
    const res = await realFetch(`${BASE}/me`, { credentials: 'same-origin', headers: { Accept: 'application/json' } }).catch(() => null);
    me = { at: Date.now(), user: res?.ok ? await res.json() : null };
    return me.user;
  }

  // Simulated SSO round trip: /?mock_sso=<provider> signs in as ada.
  const sso = new URLSearchParams(location.search).get('mock_sso');
  if (sso) {
    db.currentUser = db.users[0].id;
    save(mode, db);
    history.replaceState(null, '', '/');
  }

  window.fetch = async (input, init = {}) => {
    const url = new URL(typeof input === 'string' ? input : input.url, location.href);
    if (url.origin !== location.origin || !url.pathname.startsWith(BASE + '/')) return realFetch(input, init);
    const method = (init.method ?? 'GET').toUpperCase();
    const path = url.pathname.slice(BASE.length);
    if (fallback && path !== '/openapi.json' && isReal(method, path)) return realFetch(input, init);
    await new Promise((r) => setTimeout(r, mode === 'slow' ? 1500 : 120 + Math.random() * 180));
    if (mode === 'down') throw new TypeError('Failed to fetch');

    // Real endpoints (meta, jobs, openapi) pass through to the dev server when it's up.
    if (path === '/openapi.json') {
      baseDoc ??= await realFetch(input, init)
        .then((r) => (r.ok ? r.json() : null))
        .catch(() => null);
      return json(200, openapi(baseDoc, fallback));
    }
    if (path === '/events/stream' && !fallback) return eventStream(init.signal);
    const hit = matchers.find((m) => m.r.method === method && m.regex.test(path));
    if (!hit) {
      const sameMethodPath = matchers.some((m) => m.regex.test(path));
      if (sameMethodPath) return json(405, { title: 'Method Not Allowed', status: 405 });
      return realFetch(input, init).catch(() => json(404, { title: 'Not Found', status: 404 }));
    }
    if (method !== 'GET' && (init.headers?.['X-Requested-With'] ?? init.headers?.['x-requested-with']) !== 'oxidocket') {
      return json(403, { title: 'Forbidden', status: 403, detail: 'Missing X-Requested-With header (CSRF protection).' });
    }

    if (overloaded > 0 && method !== 'GET' && /^\/me\/tokens\b/.test(path)) {
      overloaded--;
      return json(503, { type: 'overloaded', title: 'Service Unavailable', status: 503, detail: 'the server is busy; retry shortly' }, { 'retry-after': '5' });
    }

    const user = fallback ? (hit.r.public ? null : await realUser()) : db.users.find((u) => u.id === db.currentUser);
    if (!hit.r.public && !user) return json(401, { title: 'Unauthorized', status: 401, detail: 'Sign on to continue.' });
    const m = hit.regex.exec(path);
    const params = Object.fromEntries(hit.keys.map((k, i) => [k, decodeURIComponent(m[i + 1])]));
    let body;
    try {
      body = init.body && !hit.r.binary ? JSON.parse(init.body) : init.body;
    } catch {
      return json(400, { title: 'Bad Request', status: 400, detail: 'The request body is not valid JSON.' });
    }
    try {
      const result = await hit.r.handler({ db, user, params, body: body ?? {}, query: Object.fromEntries(url.searchParams), headers: init.headers ?? {}, mode, fallback });
      save(mode, db);
      if (result instanceof Response) return result;
      return json(hit.r.status ?? 200, result, hit.r.etag ? { etag: hit.r.etag(result) } : {});
    } catch (e) {
      save(mode, db);
      if (e instanceof Problem) return json(e.body.status, e.body);
      throw e;
    }
  };
  let overloaded = 0;
  window.oxidocketMock = {
    overload(times = 1) {
      overloaded = times;
    },
    saveSettings(body) {
      const { handler } = routes.find((r) => r.op === 'updateInstanceSettings');
      handler({ db, user: { ...db.users.find((u) => u.id !== db.currentUser), is_admin: true }, body, headers: {} });
      save(mode, db);
    },
  };
  console.info(
    fallback
      ? `[mock] Fallback mode: the real server handles ${real.ops.length} operations; missing ones are simulated (scenario: ${mode}).`
      : `[mock] OxiDocket mock API active (scenario: ${mode}). Sign on as ada / oxidocket.`,
  );
}
