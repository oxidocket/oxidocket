// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// What outlives the screens, when someone leaves while it waits for an answer.
// The server is fake, the API client is not.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));

const { forgetPerson } = await import('./forget.js');
const { loadOpenApi } = await import('./openapiDoc.js');
const { api } = await import('./api.js');
const { default: DocsLink } = await import('../components/DocsLink.svelte');
const { paletteSearch } = await import('../search/palette.svelte.js');
const { loadInbox, notifications } = await import('../state/notifications.svelte.js');
const { endSession, loadSession, login, session } = await import('../state/session.svelte.js');
const { toasts } = await import('../state/toasts.svelte.js');

const person = (id) => ({ id, username: id, display_name: id, preferences: {} });
/** The requests that wait: `{ path, reply(body, status) }`. Signing on is answered at once, as `me`. */
let waiting, me;
const settle = () => new Promise((r) => setTimeout(r, 10));
const last = (path) => waiting.filter((w) => w.path.startsWith(path)).at(-1);
beforeEach(async () => {
  [waiting, me] = [[], person('ada')];
  vi.stubGlobal('fetch', (url, init) => {
    const path = url.replace('/api/v1', '');
    const { promise, resolve } = Promise.withResolvers();
    const reply = (body, status = 200) => resolve(new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } }));
    if (path === '/me') reply(me);
    else if (path === '/auth/login') reply(null);
    else waiting.push({ path, reply, signal: init.signal });
    return promise;
  });
  toasts.items = [];
  await login('ada', 'x');
});
afterEach(() => {
  endSession();
  forgetPerson();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

it.each([
  ['the sign-on page', async () => {}],
  ['the same person, signed on again', () => login('ada', 'x')],
  ['the next person', () => ((me = person('bob')), login('bob', 'x'))],
])('nothing is heard on %s', async (_, next) => {
  const heard = vi.fn();
  api.post('/things', {}).then(heard, heard);
  api.get('/things').then(heard, heard);
  loadInbox();
  await settle();
  expect(waiting).toHaveLength(3);
  endSession();
  await next();
  for (const w of waiting) w.reply({ title: 'No', status: 403 }, 403);
  await settle();
  expect(heard).not.toHaveBeenCalled();
  expect(toasts.items).toEqual([]);
});

it('keeps no promise for good that is the same for everyone', async () => {
  const doc = vi.fn();
  loadOpenApi().then(doc);
  const link = () => mount(DocsLink, { target: document.body, props: { path: 'mcp.md', children: () => {} } });
  const early = link();
  flushSync();
  await unmount(early);
  await settle();
  endSession();
  last('/openapi.json').reply({ paths: { '/api/v1/me': {} } });
  last('/meta').reply({ docs_url: 'https://docs.example.com/' });
  await settle();
  expect(doc).toHaveBeenCalledOnce();
  await login('ada', 'x');
  document.body.replaceChildren();
  const shown = link();
  await settle();
  flushSync();
  expect(document.querySelector('a')?.href).toContain('https://docs.example.com/');
  expect(waiting.filter((w) => w.path === '/meta')).toHaveLength(1);
  await unmount(shown);
});

it('asks anew who is signed on', async () => {
  loadSession();
  await settle();
  endSession();
  const again = loadSession();
  await settle();
  expect(waiting.map((w) => w.path)).toEqual(['/auth/session', '/auth/session']);
  last('/auth/session').reply({ signed_in: false });
  await again;
  expect(session.status).toBe('anon');
});

it('loads the inbox of the next person', async () => {
  loadInbox();
  await settle();
  expect(notifications.loading).toBe(true);
  endSession();
  forgetPerson();
  expect(notifications.loading).toBe(false);
});

it('does not search for what someone typed who is gone', async () => {
  vi.useFakeTimers();
  paletteSearch.request('layoffs');
  forgetPerson();
  await vi.advanceTimersByTimeAsync(1000);
  expect(waiting).toEqual([]);
  paletteSearch.request('plans');
  await vi.advanceTimersByTimeAsync(1000);
  // Issues and pages are looked for apart.
  expect(waiting.map((w) => new URLSearchParams(w.path.split('?')[1]).get('q'))).toEqual(['plans', 'plans']);
});
