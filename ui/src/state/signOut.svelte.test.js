// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Signing out deletes what is not saved in this tab, so it asks first.
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), post: vi.fn(async () => {}), list: vi.fn(async () => []) } }));

const { api } = await import('../lib/api.js');
const { hasDrafts, loadDraft, saveDraft, setDraftOwner } = await import('../lib/drafts.js');
const { baseCommands } = await import('./commands.js');
const { answerConfirm, confirmState } = await import('./confirm.svelte.js');
const { guardUnsaved, watchUnsaved } = await import('./leaveGuard.js');
const { navigate } = await import('./nav.svelte.js');
const { endSession, session } = await import('./session.svelte.js');
const { signOut } = await import('./signOut.js');

let stop = [];
beforeEach(() => {
  sessionStorage.clear();
  setDraftOwner('me');
  Object.assign(session, { status: 'authed', user: { id: 'me' }, expired: false });
  history.replaceState(null, '', '/projects');
});
afterEach(() => {
  stop.forEach((f) => f());
  stop = [];
  answerConfirm(false);
  vi.clearAllMocks();
});

it('asks nothing when everything is saved', async () => {
  stop.push(watchUnsaved(() => false));
  expect(await signOut('/login')).toBe(true);
  expect(api.post).toHaveBeenCalledWith('/auth/logout', undefined, { auth: false });
  expect(session.status).toBe('anon');
  expect(location.pathname).toBe('/login');
});
it('keeps you signed on, and your text, until you say so', async () => {
  saveDraft('OXI-1', 'comment', 'half a thought');
  const stays = signOut('/login');
  expect(confirmState.request).toMatchObject({ title: 'Sign out without saving?', danger: true });
  answerConfirm(false);
  expect(await stays).toBe(false);
  expect(api.post).not.toHaveBeenCalled();
  expect(loadDraft('OXI-1', 'comment')).toBe('half a thought');
  expect(location.pathname).toBe('/projects');

  const goes = signOut('/login');
  answerConfirm(true);
  expect(await goes).toBe(true);
  expect(session.status).toBe('anon');
  expect(Object.keys({ ...sessionStorage }).filter((k) => k.includes('draft.'))).toEqual([]);
});
it('hears of words that no draft has yet, from everything on the screen', async () => {
  // Each hands over its last words when it is asked.
  const asked = [];
  stop.push(guardUnsaved('One', () => (asked.push('one'), true)), guardUnsaved('Two', () => (asked.push('two'), false)));
  signOut();
  expect(confirmState.request?.title).toBe('Sign out without saving?');
  expect(asked).toEqual(['one', 'two']);
});
it('asks from the palette too', () => {
  saveDraft('OXI-1', 'comment', 'half a thought');
  baseCommands().find((c) => c.id === 'sign-out').run();
  expect(confirmState.request?.title).toBe('Sign out without saving?');
  expect(api.post).not.toHaveBeenCalled();
});
it('is signed out here even when the server does not answer', async () => {
  api.post.mockRejectedValueOnce(new Error('offline'));
  expect(await signOut('/login')).toBe(true);
  expect(session.status).toBe('anon');
});
it('a session that ended does not ask, and nobody has drafts then', () => {
  saveDraft('OXI-1', 'comment', 'half a thought');
  endSession();
  expect(confirmState.request).toBeNull();
  expect(hasDrafts()).toBe(false);
});
it('of two unsaved things on a screen, both can keep you there', () => {
  const second = guardUnsaved('Two');
  stop.push(guardUnsaved('One', () => false), second);
  navigate('/filters');
  expect(confirmState.request?.body).toBe('Two');
  expect(location.pathname).toBe('/projects');
  answerConfirm(false);
  second();
  navigate('/filters');
  expect(location.pathname).toBe('/filters');
});
