import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { conflictOf, fetchSettings, hasParams, hasPath, saveSettings, setMaintenance, fetchPage } from './adminApi.js';

const settings = (version, extra = {}) => ({
  instance_name: 'OxiDocket',
  maintenance: { enabled: false, message: 'Back soon', expected_end_at: null },
  version,
  ...extra,
});

function json(status, body, headers = {}) {
  return new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json', ...headers } });
}

let fetchMock;
beforeEach(() => {
  fetchMock = vi.fn();
  vi.stubGlobal('fetch', fetchMock);
});
afterEach(() => vi.unstubAllGlobals());

describe('settings with optimistic concurrency', () => {
  it('reads the ETag with the document', async () => {
    fetchMock.mockResolvedValue(json(200, settings(3), { etag: '"3"' }));
    const r = await fetchSettings();
    expect(r.etag).toBe('"3"');
    expect(r.settings.version).toBe(3);
  });

  it('falls back to the version when a proxy strips the ETag', async () => {
    fetchMock.mockResolvedValue(json(200, settings(7)));
    expect((await fetchSettings()).etag).toBe('"7"');
  });

  it('sends If-Match and returns the new version', async () => {
    fetchMock.mockResolvedValue(json(200, settings(4, { instance_name: 'Acme' }), { etag: '"4"' }));
    const r = await saveSettings({ instance_name: 'Acme' }, '"3"');
    const [url, init] = fetchMock.mock.calls[0];
    expect(url).toBe('/api/v1/admin/settings');
    expect(init.method).toBe('PATCH');
    expect(init.headers['If-Match']).toBe('"3"');
    expect(JSON.parse(init.body)).toEqual({ instance_name: 'Acme' });
    expect(r).toMatchObject({ etag: '"4"', settings: { instance_name: 'Acme' } });
  });

  it('turns a 409 into the current document and its ETag', async () => {
    const current = settings(5, { instance_name: 'Theirs' });
    fetchMock.mockResolvedValue(
      json(409, { type: 'version_conflict', title: 'Conflict', status: 409, detail: 'changed', current }, { etag: '"5"', 'content-type': 'application/problem+json' }),
    );
    const err = await saveSettings({ instance_name: 'Mine' }, '"3"').catch((e) => e);
    expect(conflictOf(err)).toEqual({ settings: current, etag: '"5"' });
  });

  it('overwrites by resending with the ETag from the conflict', async () => {
    fetchMock.mockResolvedValueOnce(json(409, { type: 'version_conflict', status: 409, current: settings(5) }, { etag: '"5"' }));
    const err = await saveSettings({ instance_name: 'Mine' }, '"3"').catch((e) => e);
    const { etag } = conflictOf(err);
    fetchMock.mockResolvedValueOnce(json(200, settings(6, { instance_name: 'Mine' }), { etag: '"6"' }));
    const r = await saveSettings({ instance_name: 'Mine' }, etag);
    expect(fetchMock.mock.calls[1][1].headers['If-Match']).toBe('"5"');
    expect(r.etag).toBe('"6"');
  });

  it('is not a conflict for other errors', async () => {
    fetchMock.mockResolvedValue(json(422, { type: 'validation_failed', status: 422, errors: { instance_name: ['x'] } }));
    const err = await saveSettings({ instance_name: '' }, '"3"').catch((e) => e);
    expect(conflictOf(err)).toBeNull();
    expect(err.fieldErrors).toEqual({ instance_name: ['x'] });
  });
});

describe('setMaintenance', () => {
  it('reads first, then replaces the whole maintenance object under If-Match', async () => {
    fetchMock
      .mockResolvedValueOnce(json(200, settings(8), { etag: '"8"' }))
      .mockResolvedValueOnce(json(200, settings(9, { maintenance: { enabled: true } }), { etag: '"9"' }));
    await setMaintenance(true);
    const [, init] = fetchMock.mock.calls[1];
    expect(init.headers['If-Match']).toBe('"8"');
    expect(JSON.parse(init.body)).toEqual({ maintenance: { enabled: true, message: 'Back soon', expected_end_at: null } });
  });

  it('drops an expected end that has already passed when switching on', async () => {
    const past = settings(2, { maintenance: { enabled: false, message: null, expected_end_at: '2020-01-01T00:00:00Z' } });
    fetchMock.mockResolvedValueOnce(json(200, past, { etag: '"2"' })).mockResolvedValueOnce(json(200, settings(3), { etag: '"3"' }));
    await setMaintenance(true);
    expect(JSON.parse(fetchMock.mock.calls[1][1].body).maintenance.expected_end_at).toBeNull();
  });
});

describe('fetchPage', () => {
  it('builds the query from params and the cursor', async () => {
    fetchMock.mockResolvedValue(json(200, { items: [1], next_cursor: 'n', total: 9 }));
    const p = await fetchPage('/admin/jobs', new URLSearchParams({ status: 'failed' }), { cursor: 'c 1', limit: 25 });
    expect(fetchMock.mock.calls[0][0]).toBe('/api/v1/admin/jobs?status=failed&limit=25&cursor=c+1');
    expect(p).toEqual({ items: [1], next_cursor: 'n', total: 9 });
  });
});

describe('hasParams', () => {
  it('detects query parameters an operation accepts', () => {
    const doc = { paths: { '/api/v1/users': { get: { parameters: [{ in: 'query', name: 'q' }, { in: 'query', name: 'is_admin' }] } } } };
    expect(hasParams(doc, '/api/v1/users', ['is_admin'])).toBe(true);
    expect(hasParams(doc, '/api/v1/users', ['is_admin', 'auth_source'])).toBe(false);
    expect(hasParams(null, '/api/v1/users', ['q'])).toBe(false);
  });
});

describe('hasPath', () => {
  it('finds operations in the OpenAPI document by path', () => {
    const doc = { paths: { '/api/v1/admin/auth-providers': { get: {} } } };
    expect(hasPath(doc, '/api/v1/admin/auth-providers')).toBe(true);
    expect(hasPath(doc, '/api/v1/admin/users/{id}/identities')).toBe(false);
    expect(hasPath(null, '/x')).toBe(false);
  });
});
