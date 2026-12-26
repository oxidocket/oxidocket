// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, tick, unmount } from 'svelte';

vi.mock('../lib/api.js', async (original) => {
  const real = await original();
  return { ...real, api: { get: vi.fn(), post: vi.fn(), put: vi.fn(), patch: vi.fn(), delete: vi.fn() } };
});

const { api, ApiError } = await import('../lib/api.js');
const { nav, startRouter } = await import('../state/nav.svelte.js');
const { session } = await import('../state/session.svelte.js');
const { setDraftOwner, saveDraft } = await import('../lib/drafts.js');
const { answerConfirm, confirmState } = await import('../state/confirm.svelte.js');
const { default: Invite } = await import('./Invite.svelte');

const LOOKUP = '/auth/invitations/lookup';
const ACCEPT = '/auth/invitations/accept';
const ada = { id: 'u-ada', username: 'ada', display_name: 'Ada', preferences: {} };
const found = { email: 'ada@example.org', expires_at: '2030-01-05T09:00:00Z', password_min_length: 12 };

/** What each POST answers; a function may throw. */
let answers;
let component;

startRouter();
beforeEach(() => {
  Object.assign(session, { status: 'anon', user: null, prefs: {}, expired: false, switchedTo: null });
  answers = { [LOOKUP]: () => found, [ACCEPT]: () => ({ user: ada }) };
  api.post.mockImplementation(async (path) => answers[path]?.());
  api.get.mockImplementation(async (path) => (path === '/me' ? ada : { name: 'Acme' }));
});
afterEach(() => {
  if (component) unmount(component);
  component = null;
  document.body.innerHTML = '';
  vi.clearAllMocks();
});

const text = () => document.body.textContent;
const field = (label) => {
  const el = [...document.querySelectorAll('label')].find((l) => l.textContent.trim().startsWith(label));
  return document.getElementById(el.htmlFor);
};
const button = (label) => [...document.querySelectorAll('button')].find((b) => b.textContent.includes(label));
const posts = (path) => api.post.mock.calls.filter((c) => c[0] === path);

function follow(href) {
  history.pushState(null, '', href);
  window.dispatchEvent(new PopStateEvent('popstate'));
  flushSync();
}
async function open(href) {
  follow(href);
  component = mount(Invite, { target: document.body });
  flushSync();
  await tick();
}
const shows = (what) => vi.waitFor(() => expect(text()).toContain(what));
function type(label, value) {
  const input = field(label);
  input.value = value;
  input.dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
}
function fill() {
  type('Username', ' ada ');
  type('Display name', 'Ada L.');
  type('Password', 'correct horse battery');
  type('Confirm password', 'correct horse battery');
}
const submit = () => document.querySelector('form').requestSubmit();

describe('Invite', () => {
  it('takes the token out of the address bar and posts it in the body', async () => {
    await open('/invite#odi_secret');
    await shows('Username');
    expect(posts(LOOKUP)).toEqual([[LOOKUP, { token: 'odi_secret' }, { auth: false }]]);
    expect(location.href).not.toContain('odi_secret');
    expect(nav.href).toBe('/invite');
    expect(text()).not.toContain('odi_secret');
    expect(field('Email').value).toBe('ada@example.org');
    expect(field('Email').readOnly).toBe(true);
    expect(text()).toContain('At least 12 characters');
  });

  it('creates the account, signs on and opens the app', async () => {
    await open('/invite#odi_secret');
    await shows('Username');
    fill();
    submit();
    await vi.waitFor(() => expect(nav.path).toBe('/'));
    expect(posts(ACCEPT)).toEqual([
      [ACCEPT, { token: 'odi_secret', username: 'ada', display_name: 'Ada L.', password: 'correct horse battery' }, { auth: false }],
    ]);
    expect(session.status).toBe('authed');
    expect(session.user.username).toBe('ada');
  });

  it('checks the form before sending it, and shows what the server refuses', async () => {
    await open('/invite#odi_secret');
    await shows('Username');
    submit();
    await shows('Choose a username.');
    expect(text()).toContain('Use at least 12 characters.');
    expect(posts(ACCEPT)).toEqual([]);

    answers[ACCEPT] = () => {
      throw new ApiError(422, { errors: { username: ['is already taken'] } });
    };
    fill();
    submit();
    await shows('is already taken');
    type('Username', 'ada2');
    await vi.waitFor(() => expect(text()).not.toContain('is already taken'));
    expect(nav.path).toBe('/invite');
  });

  it('says when the invitation cannot be used, at first or by the time of sending', async () => {
    const gone = () => {
      throw new ApiError(404, { title: 'Not Found' });
    };
    await open('/invite#odi_secret');
    await shows('Username');
    answers[ACCEPT] = gone;
    fill();
    submit();
    await shows("This invitation can't be used");
    expect(document.querySelector('form')).toBeNull();

    // A newer link followed in the same tab starts over.
    follow('/invite#odi_newer');
    await shows('Username');
    expect(posts(LOOKUP).at(-1)[1]).toEqual({ token: 'odi_newer' });
    answers[LOOKUP] = gone;
    follow('/invite#odi_old');
    await shows("This invitation can't be used");
  });

  it('explains an address without a token, e.g. after a reload', async () => {
    await open('/invite');
    await shows('Open the link in your invitation email');
    expect(posts(LOOKUP)).toEqual([]);
  });

  it('passes on why the server refuses, and can try again after a failure', async () => {
    answers[LOOKUP] = () => {
      throw new ApiError(403, { detail: 'username and password sign-on is disabled; use single sign-on' });
    };
    await open('/invite#odi_secret');
    await shows('single sign-on');

    answers[LOOKUP] = () => {
      throw new TypeError('Failed to fetch');
    };
    follow('/invite#odi_again');
    await vi.waitFor(() => expect(button('Try again')).toBeTruthy());
    answers[LOOKUP] = () => found;
    button('Try again').click();
    await shows('Username');
  });

  it('asks someone who is signed on to sign out first', async () => {
    Object.assign(session, { status: 'authed', user: { id: 'u-bob', username: 'bob', display_name: 'Bob' } });
    await open('/invite#odi_secret');
    await shows('signed on as Bob');
    expect(document.querySelector('form')).toBeNull();
    button('Sign out').click();
    await shows('Username');
    expect(posts('/auth/logout')).toHaveLength(1);
    expect(nav.path).toBe('/invite');
  });

  it('lets someone who is signed on go back to the app', async () => {
    Object.assign(session, { status: 'authed', user: { id: 'u-bob', username: 'bob', display_name: 'Bob' } });
    await open('/invite#odi_secret');
    await shows('signed on as Bob');
    [...document.querySelectorAll('a')].find((a) => a.textContent.includes('go back')).click();
    expect(nav.path).toBe('/');
    expect(session.status).toBe('authed');
    expect(posts('/auth/logout')).toEqual([]);
  });

  it('asks before it signs out someone with unsaved text', async () => {
    Object.assign(session, { status: 'authed', user: ada });
    setDraftOwner(ada.id);
    saveDraft('OXI-1', 'comment', 'half a thought');
    await open('/invite#odi_secret');
    await shows('You are signed on as Ada');
    button('Sign out').click();
    expect(confirmState.request?.title).toBe('Sign out without saving?');
    answerConfirm(false);
    await tick();
    expect(session.status).toBe('authed');
    expect(posts('/auth/logout')).toEqual([]);
  });
});
