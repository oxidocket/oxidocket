// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Signing on again: what the page shows and what the server holds agree,
// however slow the answer is. The server is fake, the API client is not.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { modelModals } from '../components/__fixtures__/modal.js';

vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {}, resume: vi.fn() }, liveState: { status: 'live' } }));

const { hasDrafts, keepForPerson, loadDraft, saveDraft } = await import('../lib/drafts.js');
const { confirmState } = await import('../state/confirm.svelte.js');
const { guardUnsaved, watchFiles } = await import('../state/leaveGuard.js');
const { endSession, login, logout, session } = await import('../state/session.svelte.js');
const { signOut } = await import('../state/signOut.js');
const { default: ReauthDialog } = await import('./ReauthDialog.svelte');

const ada = { id: 'u1', username: 'ada', display_name: 'Ada', preferences: {} };
const json = (status, body) => new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });
const refusal = () => json(401, { title: 'Unauthorized', status: 401 });

/** Whether the server has a session, what it was asked, and the answers that wait. */
let held, asked, waiting, meFails, dialog;
beforeEach(async () => {
  modelModals();
  [held, asked, waiting, meFails] = [false, [], null, false];
  vi.stubGlobal('fetch', async (url, { method }) => {
    const path = url.replace('/api/v1', '');
    asked.push(`${method} ${path}`);
    if (path === '/auth/login') {
      const answer = await (waiting?.promise ?? json(200, null));
      held = answer.ok;
      return answer;
    }
    if (path === '/auth/logout') held = false;
    if (path === '/me' && (meFails || !held)) return meFails ? json(500, { title: 'Broken', status: 500 }) : refusal();
    return json(200, path === '/me' ? ada : null);
  });
  await login('ada', 'x');
  held = false;
  session.expired = true;
  asked = [];
  waiting = Promise.withResolvers();
  dialog = mount(ReauthDialog, { target: document.body });
  flushSync();
});
afterEach(async () => {
  waiting.resolve(refusal());
  await unmount(dialog);
  endSession();
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});
const button = (name) => [...document.querySelectorAll('dialog[open] button')].find((b) => b.textContent.trim() === name);
async function submit() {
  const field = document.querySelector('input[type=password]');
  field.value = 'secret';
  field.dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
  document.querySelector('#reauth').requestSubmit();
  await vi.waitFor(() => (flushSync(), expect(asked).toEqual(['POST /auth/login'])));
}

it('offers no other account while a sign-on is on its way', async () => {
  expect(button('Use another account').disabled).toBe(false);
  await submit();
  expect(button('Use another account').disabled).toBe(true);
  waiting.resolve(refusal());
  await vi.waitFor(() => (flushSync(), expect(button('Use another account').disabled).toBe(false)));
  button('Use another account').click();
  expect([session.status, held]).toEqual(['anon', false]);
});

it('signs out only after a sign-on that is on its way, so that no session stays behind', async () => {
  await submit();
  // The command palette opens over the dialog.
  const out = signOut('/login');
  await new Promise((r) => setTimeout(r, 10));
  expect(asked).toEqual(['POST /auth/login']);
  waiting.resolve(json(200, null));
  expect(await out).toBe(true);
  expect(asked.at(-1)).toBe('POST /auth/logout');
  expect([session.status, held]).toEqual(['anon', false]);
});

it('ends a session it could not find out about', async () => {
  meFails = true;
  await submit();
  waiting.resolve(json(200, null));
  await vi.waitFor(() => (flushSync(), expect(button('Use another account').disabled).toBe(false)));
  expect(asked).toEqual(['POST /auth/login', 'GET /me', 'POST /auth/logout']);
  expect([session.expired, held]).toEqual([true, false]);
});

describe('text that is not saved', () => {
  const bob = { ...ada, id: 'u2', username: 'bob' };
  let stop = () => {};
  afterEach(() => stop());
  const leave = async (source) => {
    session.user = { ...session.user, auth_source: source };
    flushSync();
    // The open editor hands over its last words when it is asked, and only then.
    stop = guardUnsaved('Not saved.', () => (saveDraft('k7m2qx9a', 'page', 'to the last word'), true));
    button(source === 'local' ? 'Use another account' : 'Continue to sign-on').click();
    flushSync();
    stop();
  };
  /** What the next page load in this tab finds, signed on as `me`. */
  async function loadAnew(me) {
    vi.resetModules();
    const drafts = await import('../lib/drafts.js');
    drafts.setDraftOwner(me.id);
    return drafts.loadDraft('k7m2qx9a', 'page');
  }

  it.each(['local', 'ldap', 'oidc', 'saml'])('waits in the tab for the same person, also over a page load (%s)', async (source) => {
    await leave(source);
    expect(confirmState.request).toBeNull();
    expect(location.pathname).toBe('/login');
    expect(session.status).toBe('anon');
    // Nobody is signed on: it is nobody's.
    expect([loadDraft('k7m2qx9a', 'page'), hasDrafts()]).toEqual([null, false]);
    expect(await loadAnew(ada)).toBe('to the last word');
    waiting.resolve(json(200, null));
    await login('ada', 'x');
    expect(loadDraft('k7m2qx9a', 'page')).toBe('to the last word');
  });
  it('is gone before another person sees anything', async () => {
    keepForPerson('table', 'x');
    await leave('oidc');
    expect(await loadAnew(bob)).toBeNull();
    expect(Object.keys({ ...sessionStorage }).filter((k) => /draft\.|kept\./.test(k))).toEqual([]);
  });
  it('is gone when someone signs out', async () => {
    saveDraft('k7m2qx9a', 'page', 'words');
    await logout();
    expect(await loadAnew(ada)).toBeNull();
  });
  it('the dialog says what is kept, and which files are not', async () => {
    const says = () => (flushSync(), document.querySelector('dialog[open]').textContent.replace(/\s+/g, ' '));
    expect(says()).toContain('Sign on here and everything on this screen stays as it is');
    expect(says()).toContain('is kept in this tab until someone else signs on');
    stop = watchFiles(() => ['plan.pdf']);
    session.user = { ...session.user, auth_source: 'oidc' };
    expect(says()).not.toContain('everything on this screen');
    expect(says()).toContain('is kept in this tab until someone else signs on');
    expect(says()).toContain('Anything else that is not saved');
    expect(says()).toContain('plan.pdf is not uploaded and will be gone.');
  });
});
