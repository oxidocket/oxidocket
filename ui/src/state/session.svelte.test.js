// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../lib/api.js', async (original) => {
  const real = await original();
  return { ...real, api: { get: vi.fn(), post: vi.fn(), put: vi.fn(), patch: vi.fn(), delete: vi.fn() } };
});

const { api, ApiError } = await import('../lib/api.js');
const { session, loadSession, verifyIdentity } = await import('./session.svelte.js');

const ada = { id: 'u-ada', username: 'ada', display_name: 'Ada', preferences: { theme: 'dark' } };
const bob = { id: 'u-bob', username: 'bob', display_name: 'Bob', preferences: {} };

beforeEach(() => {
  Object.assign(session, { status: 'loading', user: null, prefs: {}, expired: false, switchedTo: null });
  vi.clearAllMocks();
});
afterEach(() => vi.clearAllMocks());

describe('loadSession', () => {
  it('probes /auth/session, never /me, so anonymous loads make no 401', async () => {
    api.get.mockResolvedValue({ signed_in: false });
    await loadSession();
    expect(session.status).toBe('anon');
    expect(api.get.mock.calls.map((c) => c[0])).toEqual(['/auth/session']);
  });

  it('adopts the user from the probe', async () => {
    api.get.mockResolvedValue({ signed_in: true, me: ada });
    await loadSession();
    expect(session.status).toBe('authed');
    expect(session.user.username).toBe('ada');
    expect(session.prefs.theme).toBe('dark');
  });

  it('falls back to GET /me when an older server lacks the probe (rolling upgrade)', async () => {
    api.get.mockImplementation(async (path) => {
      if (path === '/auth/session') throw new ApiError(404, { title: 'Not Found' });
      if (path === '/me') return ada;
      throw new Error(path);
    });
    await loadSession();
    expect(session.status).toBe('authed');
    expect(session.user.username).toBe('ada');
  });

  it('…and treats a 401 from that fallback as signed out', async () => {
    api.get.mockImplementation(async (path) => {
      throw new ApiError(path === '/auth/session' ? 404 : 401, { title: 'x' });
    });
    await loadSession();
    expect(session.status).toBe('anon');
  });

  it('reports an unreachable server', async () => {
    api.get.mockRejectedValue(new ApiError(503, { title: 'Service Unavailable' }));
    await loadSession();
    expect(session.status).toBe('unreachable');
  });

  it('a signed-in tab whose session ended asks to sign in again', async () => {
    Object.assign(session, { status: 'authed', user: { id: ada.id } });
    api.get.mockResolvedValue({ signed_in: false });
    await loadSession();
    expect(session.expired).toBe(true);
    expect(session.status).toBe('authed'); // keep the page; the re-auth dialog covers it
  });
});

describe('verifyIdentity', () => {
  it('another account in this browser replaces the re-auth prompt (no stacked dialogs)', async () => {
    Object.assign(session, { status: 'authed', user: { id: ada.id }, expired: true });
    api.get.mockResolvedValue({ signed_in: true, me: bob });
    await verifyIdentity();
    expect(session.switchedTo?.username).toBe('bob');
    expect(session.expired).toBe(false);
  });

  it('the same account signing in elsewhere ends the re-auth prompt', async () => {
    Object.assign(session, { status: 'authed', user: { id: ada.id }, expired: true });
    api.get.mockResolvedValue({ signed_in: true, me: ada });
    await verifyIdentity();
    expect(session.expired).toBe(false);
    expect(session.switchedTo).toBeNull();
  });

  it('signed out elsewhere asks to sign in again', async () => {
    Object.assign(session, { status: 'authed', user: { id: ada.id } });
    api.get.mockResolvedValue({ signed_in: false });
    await verifyIdentity();
    expect(session.expired).toBe(true);
  });
});

describe('signing out', () => {
  it('forgets the remembered tab titles (they name issues and projects)', async () => {
    const { logout, endSession } = await import('./session.svelte.js');
    const { cachedTitle, rememberTitle } = await import('../lib/tabTitle.js');
    for (const leave of [() => logout(), () => endSession()]) {
      rememberTitle('/issues/WR-1', 'WR-1 Secret plan – Website Relaunch – Projects – Acme Tracker');
      session.status = 'authed';
      session.user = ada;
      api.post.mockResolvedValue(undefined);
      await leave();
      expect(cachedTitle('/issues/WR-1')).toBeNull();
    }
  });
});
