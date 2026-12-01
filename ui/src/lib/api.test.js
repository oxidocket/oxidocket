import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api, ApiError, onUnauthorized, onBeforeWrite, itemsOf } from './api.js';

function respond(status, body, type = 'application/json') {
  const text = body === undefined ? '' : typeof body === 'string' ? body : JSON.stringify(body);
  return new Response(status === 204 ? null : text, { status, headers: { 'content-type': type } });
}

let fetchMock;
beforeEach(() => {
  fetchMock = vi.fn();
  vi.stubGlobal('fetch', fetchMock);
});
afterEach(() => {
  vi.unstubAllGlobals();
  onUnauthorized(null);
  onBeforeWrite(null);
});

describe('write guard', () => {
  it('refuses writes, but not reads, while the guard objects', async () => {
    fetchMock.mockImplementation(async () => respond(200, { ok: true }));
    let reason = 'Your account changed in another tab.';
    onBeforeWrite(() => reason);
    await expect(api.patch('/issues/OXI-1', { summary: 'x' })).rejects.toMatchObject({ status: 0, message: reason, blocked: true });
    await expect(api.post('/issues/OXI-1/comments', { body: 'x' })).rejects.toBeInstanceOf(ApiError);
    expect(fetchMock).not.toHaveBeenCalled();
    await api.get('/me');
    expect(fetchMock).toHaveBeenCalledTimes(1);
    reason = null;
    await api.patch('/issues/OXI-1', { summary: 'x' });
    expect(fetchMock).toHaveBeenCalledTimes(2);
  });

  it('makes writes wait for a pending check', async () => {
    fetchMock.mockImplementation(async () => respond(200, { ok: true }));
    let settle;
    onBeforeWrite(() => new Promise((res) => (settle = res)));
    const pending = api.patch('/issues/OXI-1', { summary: 'x' });
    await Promise.resolve();
    expect(fetchMock).not.toHaveBeenCalled();
    settle(null);
    await pending;
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it('lets sign-in and sign-out through (they establish identity)', async () => {
    fetchMock.mockResolvedValue(respond(204));
    onBeforeWrite(() => 'blocked');
    await api.post('/auth/logout', undefined, { auth: false });
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });
});

describe('request', () => {
  it('prefixes /api/v1 and sends the CSRF header and same-origin credentials', async () => {
    fetchMock.mockResolvedValue(respond(200, { ok: true }));
    await api.get('/me');
    const [url, init] = fetchMock.mock.calls[0];
    expect(url).toBe('/api/v1/me');
    expect(init.method).toBe('GET');
    expect(init.credentials).toBe('same-origin');
    expect(init.headers['X-Requested-With']).toBe('oxidocket');
  });

  it('serialises JSON bodies', async () => {
    fetchMock.mockResolvedValue(respond(201, { id: 1 }));
    expect(await api.post('/projects', { key: 'OXI' })).toEqual({ id: 1 });
    const init = fetchMock.mock.calls[0][1];
    expect(init.headers['Content-Type']).toBe('application/json');
    expect(init.body).toBe('{"key":"OXI"}');
  });

  it('returns null for 204', async () => {
    fetchMock.mockResolvedValue(respond(204));
    expect(await api.delete('/me/tokens/1')).toBeNull();
  });

  it('throws ApiError carrying the problem and field errors', async () => {
    fetchMock.mockResolvedValue(
      respond(422, { title: 'Validation failed', detail: 'Check the fields', errors: { key: ['taken'] } }, 'application/problem+json'),
    );
    const err = await api.post('/projects', {}).catch((e) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect(err.status).toBe(422);
    expect(err.message).toBe('Check the fields');
    expect(err.fieldErrors).toEqual({ key: ['taken'] });
  });

  it('wraps non-JSON error bodies', async () => {
    fetchMock.mockResolvedValue(respond(502, 'Bad gateway', 'text/plain'));
    const err = await api.get('/meta').catch((e) => e);
    expect(err.status).toBe(502);
    expect(err.message).toBe('Bad gateway');
  });

  it('turns network failures into a status-0 ApiError', async () => {
    fetchMock.mockRejectedValue(new TypeError('Failed to fetch'));
    const err = await api.get('/meta').catch((e) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect(err.status).toBe(0);
    expect(err.message).toMatch(/reach the server/);
  });

  it('rethrows aborts untouched', async () => {
    const abort = new DOMException('aborted', 'AbortError');
    fetchMock.mockRejectedValue(abort);
    await expect(api.get('/meta')).rejects.toBe(abort);
  });

  it('calls the unauthorized handler on 401 unless the caller opts out', async () => {
    const handler = vi.fn();
    onUnauthorized(handler);
    fetchMock.mockResolvedValue(respond(401, { title: 'Unauthorized' }));
    await api.get('/me').catch(() => {});
    expect(handler).toHaveBeenCalledTimes(1);
    fetchMock.mockResolvedValue(respond(401, { title: 'Unauthorized' }));
    await api.post('/auth/login', {}, { auth: false }).catch(() => {});
    expect(handler).toHaveBeenCalledTimes(1);
  });
});

describe('itemsOf / api.list', () => {
  it('accepts bare arrays and Page objects', () => {
    expect(itemsOf([1, 2])).toEqual([1, 2]);
    expect(itemsOf({ items: [3], next_cursor: null })).toEqual([3]);
    expect(itemsOf(null)).toEqual([]);
  });

  it('follows next_cursor until exhausted, up to a page cap', async () => {
    fetchMock
      .mockResolvedValueOnce(respond(200, { items: [1], next_cursor: 'c1' }))
      .mockResolvedValueOnce(respond(200, { items: [2], next_cursor: null }));
    expect(await api.list('/projects?limit=1')).toEqual([1, 2]);
    expect(fetchMock.mock.calls[1][0]).toBe('/api/v1/projects?limit=1&cursor=c1');
  });
});

describe('api.send (explorer)', () => {
  it('never throws on HTTP errors and reports status, headers, timing and body', async () => {
    fetchMock.mockResolvedValue(respond(404, { title: 'Not Found' }, 'application/problem+json'));
    const r = await api.send('GET', '/nope');
    expect(r.status).toBe(404);
    expect(r.ok).toBe(false);
    expect(r.headers['content-type']).toBe('application/problem+json');
    expect(r.data).toEqual({ title: 'Not Found' });
    expect(typeof r.ms).toBe('number');
  });

  it('passes a raw string body through as JSON', async () => {
    fetchMock.mockResolvedValue(respond(200, {}));
    await api.send('POST', '/x', { raw: '{"a":1}' });
    const init = fetchMock.mock.calls[0][1];
    expect(init.body).toBe('{"a":1}');
    expect(init.headers['Content-Type']).toBe('application/json');
  });
});
