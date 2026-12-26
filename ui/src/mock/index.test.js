// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { readFileSync } from 'node:fs';
import { afterAll, beforeAll, describe, expect, it, vi } from 'vitest';
import { installMock } from './index.js';

const realFetch = window.fetch;
const call = async (method, path, body) => {
  const res = await window.fetch(`/api/v1${path}`, { method, headers: { 'X-Requested-With': 'oxidocket' }, body: body && JSON.stringify(body) });
  return { status: res.status, body: await res.json() };
};

beforeAll(async () => {
  vi.spyOn(console, 'info').mockImplementation(() => {});
  window.fetch = vi.fn(async () => new Response(null, { status: 404 }));
  await installMock();
  await call('POST', '/auth/login', { username: 'ada', password: 'oxidocket' });
});
afterAll(() => {
  window.fetch = realFetch;
  vi.restoreAllMocks();
});

describe('the mock API', () => {
  it('leaves the expiry of a token alone when a change does not mention it', async () => {
    const token = (await call('GET', '/me/tokens')).body.find((t) => t.expires_at && Date.parse(t.expires_at) > Date.now());
    const kept = await call('PATCH', `/me/tokens/${token.id}`, {});
    expect(kept).toMatchObject({ status: 200, body: { expires_at: token.expires_at } });
    expect((await call('PATCH', `/me/tokens/${token.id}`, { expires_at: null })).body.expires_at).toBeNull();
  });

  it('can be too busy for a token write, as the server is while the settings change', async () => {
    window.oxidocketMock.overload(1);
    const busy = await window.fetch('/api/v1/me/tokens', { method: 'POST', headers: { 'X-Requested-With': 'oxidocket' }, body: '{}' });
    expect([busy.status, busy.headers.get('retry-after'), (await busy.json()).type]).toEqual([503, '5', 'overloaded']);
    expect((await call('POST', '/me/tokens', { name: 'CI', scopes: ['read'], expires_at: null })).status).not.toBe(503);
  });

  it("announces another administrator's change", async () => {
    const abort = new AbortController();
    const res = await window.fetch('/api/v1/events/stream', { signal: abort.signal });
    const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
    expect((await reader.read()).value).toContain('event: ready');
    const { version } = (await call('GET', '/admin/settings')).body;
    window.oxidocketMock.saveSettings({ max_token_lifetime_days: 90, existing_tokens: { action: 'keep' } });
    expect((await reader.read()).value).toContain(`"kind":"settings.updated","data":{"version":${version + 1}}`);
    const now = (await call('GET', '/admin/settings')).body;
    expect(now).toMatchObject({ version: version + 1, max_token_lifetime_days: 90 });
    expect(now.updated_by.username).not.toBe('ada');
    abort.abort();
    await expect(reader.read()).rejects.toThrow();
  });

  it('tells owners when their tokens change, as the server does', async () => {
    const abort = new AbortController();
    const res = await window.fetch('/api/v1/events/stream', { signal: abort.signal });
    const seen = [];
    res.body.pipeThrough(new TextDecoderStream()).pipeTo(new WritableStream({ write: (chunk) => void seen.push(...[...chunk.matchAll(/^data: (.*"topic".*)$/gm)].map((m) => JSON.parse(m[1]))) })).catch(() => {});
    const events = async (act) => {
      seen.length = 0;
      await act();
      await new Promise((r) => setTimeout(r));
      return seen.filter((e) => e.topic === `user:${me.id}`).map((e) => e.kind);
    };
    const me = (await call('GET', '/me')).body;
    const inDays = (n) => new Date(Date.now() + n * 864e5).toISOString();
    window.oxidocketMock.saveSettings({ max_token_lifetime_days: null });
    const make = async () => (await call('POST', '/me/tokens', { name: 'CI', scopes: ['read'], expires_at: null })).body.id;
    const token = await make();
    await make();
    expect(await events(() => call('PATCH', `/me/tokens/${token}`, {}))).toEqual([]);
    expect(await events(() => call('PATCH', `/me/tokens/${token}`, { expires_at: inDays(80) }))).toEqual(['token.updated']);
    const enforce = (action) => events(() => window.oxidocketMock.saveSettings({ max_token_lifetime_days: 30, existing_tokens: action }));
    expect(await enforce({ action: 'keep' })).toEqual([]);
    expect(await enforce({ action: 'grace', days: 40 })).toEqual(['token.updated']);
    expect(await enforce({ action: 'expire_now' })).toEqual(['token.revoked']);
    expect(await events(() => window.fetch(`/api/v1/me/tokens/${token}`, { method: 'DELETE', headers: { 'X-Requested-With': 'oxidocket' } }))).toEqual(['token.revoked']);
    abort.abort();
  });

  it('names its token and settings operations as the server does', async () => {
    const server = JSON.parse(readFileSync('src/routes/explorer/__fixtures__/openapi.json', 'utf8')).paths;
    const mine = (await call('GET', '/openapi.json')).body.paths;
    const names = (paths) => Object.entries(paths).filter(([p]) => /\/(me\/token|admin\/(settings|token-policy))/.test(p) && server[p]).flatMap(([p, item]) => Object.entries(item).filter(([m]) => mine[p]?.[m]).map(([m, op]) => `${m} ${p} ${op.operationId}`)).sort();
    expect(names(mine).length).toBeGreaterThan(5);
    expect(names(mine)).toEqual(names(server));
  });
});
