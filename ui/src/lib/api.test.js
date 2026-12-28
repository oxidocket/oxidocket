// SPDX-License-Identifier: MPL-2.0

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { serverNow } from './clock.js';
import { api, ApiError, onAnswer, onUnauthorized, onBeforeWrite, onIdentityChanged, onMaintenance, retryPhrase, setDisplayedUser, setInstanceName, itemsOf } from './api.js';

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
  setDisplayedUser(null);
  onIdentityChanged(null);
});

it('learns the time of the server from every answer', async () => {
  const at = async (server) => {
    fetchMock.mockResolvedValue(new Response('{}', { headers: { 'content-type': 'application/json', date: new Date(server).toUTCString() } }));
    await api.get('/me');
    return Math.abs(serverNow() - server);
  };
  expect(await at(Date.now() - 45 * 60_000)).toBeLessThan(3000);
  expect(await at(Date.now())).toBeLessThan(3000);
});

it('hands every successful answer on, and no error or file', async () => {
  const heard = vi.fn();
  onAnswer(heard);
  fetchMock.mockImplementation(async () => respond(200, { id: 'p' }));
  await api.get('/pages/p');
  await api.patch('/pages/p', {});
  await api.get('/attachments/a/content', { blob: true });
  fetchMock.mockImplementation(async () => respond(404, { type: 'not_found' }));
  await api.get('/pages/q').catch(() => {});
  expect(heard.mock.calls).toEqual([[{ id: 'p' }], [{ id: 'p' }]]);
  onAnswer(null);
});

describe('displayed user', () => {
  it('names the shown user on writes, never on reads or sign-in/out', async () => {
    fetchMock.mockImplementation(async () => respond(200, { ok: true }));
    setDisplayedUser('user-1');
    await api.patch('/issues/OXI-1', { summary: 'x' });
    await api.get('/me');
    await api.post('/auth/logout', undefined, { auth: false });
    const headers = fetchMock.mock.calls.map(([, init]) => init.headers['X-Oxidocket-User']);
    expect(headers).toEqual(['user-1', undefined, undefined]);
  });

  it('sends nothing before anyone is shown', async () => {
    fetchMock.mockImplementation(async () => respond(200, { ok: true }));
    await api.post('/projects', { key: 'OXI' });
    expect(fetchMock.mock.calls[0][1].headers['X-Oxidocket-User']).toBeUndefined();
  });

  it('reports a 409 identity_changed: the write was refused, the account changed', async () => {
    fetchMock.mockImplementation(async () => respond(409, { type: 'identity_changed', title: 'Conflict', status: 409 }));
    const changed = vi.fn();
    onIdentityChanged(changed);
    setDisplayedUser('user-1');
    const err = await api.patch('/issues/OXI-1', { summary: 'x' }).catch((e) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect(err.identityChanged).toBe(true);
    expect(changed).toHaveBeenCalledTimes(1);
  });

  it('treats other conflicts as ordinary errors', async () => {
    fetchMock.mockImplementation(async () => respond(409, { type: 'conflict', title: 'Conflict', status: 409 }));
    const changed = vi.fn();
    onIdentityChanged(changed);
    const err = await api.patch('/issues/OXI-1', { summary: 'x' }).catch((e) => e);
    expect(err.identityChanged).toBeFalsy();
    expect(changed).not.toHaveBeenCalled();
  });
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

describe('maintenance mode (503)', () => {
  // The server's detail already says when to retry (e.g. "… Try again in about 10 minutes.").
  const maintenance = (retryAfter, detail = 'Upgrading the database. Try again in about 10 minutes.') =>
    new Response(JSON.stringify({ type: 'maintenance', title: 'Service Unavailable', status: 503, detail }), {
      status: 503,
      headers: { 'content-type': 'application/problem+json', ...(retryAfter == null ? {} : { 'retry-after': String(retryAfter) }) },
    });
  afterEach(() => onMaintenance(null));

  it('throws a friendly ApiError carrying Retry-After and notifies the handler', async () => {
    const handler = vi.fn();
    onMaintenance(handler);
    fetchMock.mockResolvedValue(maintenance(600));
    const err = await api.post('/projects', {}).catch((e) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect(err.status).toBe(503);
    expect(err.maintenance).toBe(true);
    expect(err.retryAfter).toBe(600);
    expect(err.message).toBe('Upgrading the database. Try again in about 10 minutes.');
    expect(handler).toHaveBeenCalledWith(err);
  });

  it('ignores 503s that are not maintenance', async () => {
    const handler = vi.fn();
    onMaintenance(handler);
    fetchMock.mockResolvedValue(respond(503, { type: 'unavailable', title: 'Down', detail: 'Database unreachable' }, 'application/problem+json'));
    const err = await api.post('/projects', {}).catch((e) => e);
    expect(err.maintenance).toBe(false);
    expect(err.message).toBe('Database unreachable');
    expect(handler).not.toHaveBeenCalled();
  });

  it('uses the server’s detail as is, without adding its own retry text', async () => {
    fetchMock.mockResolvedValue(maintenance(600, 'Upgrading the database. Try again in about 10 minutes.'));
    const err = await api.post('/x', {}).catch((e) => e);
    expect(err.message).toBe('Upgrading the database. Try again in about 10 minutes.');
    expect(err.message.match(/Try again/g)).toHaveLength(1);
  });

  it('copes with a missing or HTTP-date Retry-After', async () => {
    fetchMock.mockResolvedValue(maintenance(null, ''));
    const a = await api.patch('/me', {}).catch((e) => e);
    expect(a.retryAfter).toBeNull();
    expect(a.message).toBe('OxiDocket is in maintenance mode, so changes are paused. Try again in a few minutes.');
    fetchMock.mockResolvedValue(maintenance(new Date(Date.now() + 90_000).toUTCString()));
    const b = await api.patch('/me', {}).catch((e) => e);
    expect(b.retryAfter).toBeGreaterThan(60);
    expect(b.retryAfter).toBeLessThanOrEqual(90);
  });

  it('falls back to a default sentence without a detail, naming the instance', async () => {
    fetchMock.mockResolvedValue(maintenance(30, ''));
    const err = await api.delete('/x').catch((e) => e);
    expect(err.message).toBe('OxiDocket is in maintenance mode, so changes are paused. Try again in about a minute.');
    setInstanceName('Acme Tracker');
    fetchMock.mockResolvedValue(maintenance(30, ''));
    const named = await api.delete('/x').catch((e) => e);
    expect(named.message).toBe('Acme Tracker is in maintenance mode, so changes are paused. Try again in about a minute.');
    setInstanceName('OxiDocket');
  });

  it('ends a detail without final punctuation with a full stop', async () => {
    fetchMock.mockResolvedValue(maintenance(600, 'Upgrading the database'));
    const err = await api.post('/x', {}).catch((e) => e);
    expect(err.message).toBe('Upgrading the database.');
  });
});

describe('retryPhrase', () => {
  it('rounds to friendly units', () => {
    expect(retryPhrase(null)).toBe('in a few minutes');
    expect(retryPhrase(20)).toBe('in about a minute');
    expect(retryPhrase(89)).toBe('in about a minute');
    expect(retryPhrase(300)).toBe('in about 5 minutes');
    expect(retryPhrase(3600)).toBe('in about an hour');
    expect(retryPhrase(3 * 3600 + 600)).toBe('in about 3 hours');
  });
});

describe('response headers and ETags', () => {
  it('returns the bytes with { bytes: true }, and still understands an error', async () => {
    fetchMock.mockResolvedValueOnce(new Response(new Uint8Array([0, 255, 128])));
    expect([...new Uint8Array(await api.get('/attachments/a/content', { bytes: true }))]).toEqual([0, 255, 128]);
    fetchMock.mockResolvedValue(new Response('{"title":"Gone"}', { status: 404, headers: { 'content-type': 'application/problem+json' } }));
    await expect(api.get('/attachments/a/content', { bytes: true })).rejects.toMatchObject({ status: 404, message: 'Gone' });
  });

  it('returns data plus the ETag with { full: true }', async () => {
    fetchMock.mockResolvedValue(new Response('{"version":3}', { status: 200, headers: { 'content-type': 'application/json', etag: '"3"' } }));
    const r = await api.get('/admin/settings', { full: true });
    expect(r.data).toEqual({ version: 3 });
    expect(r.etag).toBe('"3"');
  });

  it('reports 304 Not Modified as unchanged for a conditional { full: true } read', async () => {
    fetchMock.mockResolvedValue(new Response(null, { status: 304, headers: { etag: '"3"' } }));
    const r = await api.get('/boards/b/view', { full: true, headers: { 'If-None-Match': '"3"' } });
    expect(r).toEqual(expect.objectContaining({ data: null, notModified: true, etag: '"3"' }));
    expect(fetchMock.mock.calls[0][1].headers['If-None-Match']).toBe('"3"');
  });

  it('exposes the ETag of an error response (409 conflicts)', async () => {
    fetchMock.mockResolvedValue(
      new Response('{"type":"version_conflict","title":"Conflict","status":409,"current":{"version":4}}', {
        status: 409,
        headers: { 'content-type': 'application/problem+json', etag: '"4"' },
      }),
    );
    const err = await api.patch('/admin/settings', {}, { headers: { 'If-Match': '"3"' } }).catch((e) => e);
    expect(fetchMock.mock.calls[0][1].headers['If-Match']).toBe('"3"');
    expect(err.status).toBe(409);
    expect(err.etag).toBe('"4"');
    expect(err.problem.current.version).toBe(4);
  });
});

/** A scriptable XMLHttpRequest: the test drives progress and the response. */
function fakeXhr() {
  const sent = [];
  class FakeXhr {
    constructor() {
      this.headers = {};
      this.upload = {};
      this.status = 0;
      this.responseText = '';
      this.responseHeaders = {};
      sent.push(this);
    }
    open(method, url) {
      Object.assign(this, { method, url });
    }
    setRequestHeader(k, v) {
      this.headers[k] = v;
    }
    getResponseHeader(k) {
      return this.responseHeaders[k.toLowerCase()] ?? null;
    }
    send(body) {
      this.body = body;
    }
    abort() {
      this.onabort?.();
    }
    respond(status, body, type = 'application/json') {
      this.status = status;
      this.responseText = typeof body === 'string' ? body : JSON.stringify(body);
      this.responseHeaders['content-type'] = type;
      this.onload?.();
    }
  }
  return { FakeXhr, sent };
}

const settle = async () => {
  for (let i = 0; i < 5; i++) await Promise.resolve();
};

describe('upload', () => {
  it('sends the form like any write, reports progress and returns the body', async () => {
    const { FakeXhr, sent } = fakeXhr();
    vi.stubGlobal('XMLHttpRequest', FakeXhr);
    setDisplayedUser('user-1');
    const progress = [];
    const form = new FormData();
    const done = api.upload('/projects/import', form, { onProgress: (p) => progress.push(p) });
    await settle();
    const x = sent[0];
    expect([x.method, x.url, x.body]).toEqual(['POST', '/api/v1/projects/import', form]);
    expect(x.headers).toMatchObject({ 'X-Requested-With': 'oxidocket', Accept: 'application/json', 'X-Oxidocket-User': 'user-1' });
    x.upload.onprogress({ lengthComputable: true, loaded: 50, total: 200 });
    x.respond(201, { id: 'imp-1', ready: true });
    expect(await done).toEqual({ id: 'imp-1', ready: true });
    expect(progress).toEqual([0.25]);
  });

  it('sends a file with headers of its own, and nothing once it is canceled', async () => {
    const { FakeXhr, sent } = fakeXhr();
    vi.stubGlobal('XMLHttpRequest', FakeXhr);
    const file = new Blob(['x']);
    const done = api.upload('/projects/OXI/attachments', file, { headers: { 'Content-Disposition': 'attachment' } });
    await settle();
    expect(sent[0].body).toBe(file);
    expect(sent[0].headers).toMatchObject({ 'Content-Disposition': 'attachment', 'X-Requested-With': 'oxidocket' });
    sent[0].respond(201, {});
    await done;
    await expect(api.upload('/x', file, { signal: AbortSignal.abort() })).rejects.toThrow('canceled');
    expect(sent).toHaveLength(1);
  });

  it('maps refusals to ApiError like other requests (field errors, 401)', async () => {
    const { FakeXhr, sent } = fakeXhr();
    vi.stubGlobal('XMLHttpRequest', FakeXhr);
    const lost = vi.fn();
    onUnauthorized(lost);
    let done = api.upload('/admin/import', new FormData());
    await settle();
    sent[0].respond(422, { type: 'validation_failed', title: 'x', status: 422, detail: 'this is a project archive', errors: { file: ['not an instance archive'] } }, 'application/problem+json');
    let err = await done.catch((e) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect(err.status).toBe(422);
    expect(err.fieldErrors.file).toEqual(['not an instance archive']);
    done = api.upload('/admin/import', new FormData());
    await settle();
    sent[1].respond(401, { type: 'unauthenticated', title: 'x', status: 401 }, 'application/problem+json');
    err = await done.catch((e) => e);
    expect(err.status).toBe(401);
    expect(lost).toHaveBeenCalled();
  });

  it('is refused before sending while the write guard objects', async () => {
    const { FakeXhr, sent } = fakeXhr();
    vi.stubGlobal('XMLHttpRequest', FakeXhr);
    onBeforeWrite(() => 'This tab is no longer signed in as Ada.');
    const err = await api.upload('/admin/import', new FormData()).catch((e) => e);
    expect(err.blocked).toBe(true);
    expect(sent).toHaveLength(0);
  });

  it('aborts with the signal, and reports network failures', async () => {
    const { FakeXhr, sent } = fakeXhr();
    vi.stubGlobal('XMLHttpRequest', FakeXhr);
    const ctrl = new AbortController();
    const done = api.upload('/admin/import', new FormData(), { signal: ctrl.signal });
    await settle();
    ctrl.abort();
    expect((await done.catch((e) => e)).name).toBe('AbortError');
    const net = api.upload('/admin/import', new FormData());
    await settle();
    sent[1].onerror();
    expect((await net.catch((e) => e)).status).toBe(0);
  });
});
