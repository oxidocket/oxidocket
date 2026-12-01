// Admin API helpers shared by the console screens and palette commands.
import { api, BASE } from '../../../lib/api.js';
import { loadOpenApi } from '../../../lib/openapiDoc.js';

const etagOf = (etag, doc) => etag ?? `"${doc?.version ?? 0}"`;

/** `GET /admin/settings` plus the ETag to send back as `If-Match`. */
export async function fetchSettings() {
  const { data, etag } = await api.get('/admin/settings', { full: true });
  return { settings: data, etag: etagOf(etag, data) };
}

/**
 * `PATCH /admin/settings` with `If-Match`. A 409 means someone else saved
 * first: `conflictOf(err)` gives their document and its ETag.
 */
export async function saveSettings(patch, etag) {
  const { data, etag: next } = await api.patch('/admin/settings', patch, { full: true, headers: { 'If-Match': etag } });
  return { settings: data, etag: etagOf(next, data) };
}

/** The current document from a version conflict, or null for any other error. */
export function conflictOf(err) {
  const current = err?.status === 409 ? err.problem?.current : null;
  return current ? { settings: current, etag: etagOf(err.etag, current) } : null;
}

/**
 * Switch maintenance mode, keeping its message. Reads first so the change
 * applies to the latest version; an expected end in the past is dropped
 * (the server only accepts future ones).
 */
export async function setMaintenance(enabled) {
  const { settings, etag } = await fetchSettings();
  const m = { ...settings.maintenance, enabled };
  if (enabled && m.expected_end_at && Date.parse(m.expected_end_at) <= Date.now()) m.expected_end_at = null;
  return saveSettings({ maintenance: m }, etag);
}

/** One page of a console list: `{ items, next_cursor, total? }`. */
export async function fetchPage(path, params = new URLSearchParams(), { cursor, limit = 50, signal } = {}) {
  const q = new URLSearchParams(params);
  q.set('limit', String(limit));
  if (cursor) q.set('cursor', cursor);
  const data = await api.get(`${path}?${q}`, { signal });
  return { items: data?.items ?? [], next_cursor: data?.next_cursor ?? null, ...(data?.total == null ? {} : { total: data.total }) };
}

export const hasPath = (doc, path) => !!doc?.paths?.[path];

/** Does `GET path` take all of these query parameters? */
export function hasParams(doc, path, names) {
  const params = doc?.paths?.[path]?.get?.parameters ?? [];
  return names.every((n) => params.some((p) => p.in === 'query' && p.name === n));
}

/** Optional admin APIs this server offers (SSO may land later). */
export async function adminFeatures() {
  const doc = await loadOpenApi().catch(() => null);
  return {
    authProviders: hasPath(doc, `${BASE}/admin/auth-providers`),
    authSettings: hasPath(doc, `${BASE}/admin/auth-settings`),
    providerImpact: hasPath(doc, `${BASE}/admin/auth-providers/{id}/impact`),
    identities: hasPath(doc, `${BASE}/admin/users/{id}/identities`),
    /** GET /users filters by role and sign-in method on the server. */
    userFilters: hasParams(doc, `${BASE}/users`, ['is_admin', 'auth_source']),
  };
}
