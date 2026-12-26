// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../lib/api.js', async (original) => {
  const real = await original();
  return { ...real, api: { get: vi.fn(), list: vi.fn(), post: vi.fn(), put: vi.fn(), patch: vi.fn(), delete: vi.fn() } };
});
let emit = null;
vi.mock('./live.svelte.js', () => ({
  live: {
    subscribe: vi.fn((_topics, handler) => {
      emit = handler;
      return () => (emit = null);
    }),
  },
}));

const { api } = await import('../lib/api.js');
const { noteServerTime, serverNow } = await import('../lib/clock.js');
const { session } = await import('./session.svelte.js');
const { tokens, createToken, dismissWarnings, followTokens, loadTokens, revokeToken, setTokenExpiry, warnings } = await import('./tokens.svelte.js');

const inDays = (n) => new Date(Date.now() + n * 864e5).toISOString();
const token = (id, days) => ({ id, name: id, created_at: inDays(-20), expires_at: inDays(days) });
const signOn = (id) => Object.assign(session, { status: 'authed', user: { id }, switchedTo: null });
const settle = () => new Promise((r) => setTimeout(r));
const shown = () => warnings().map((t) => t.id);
/** The answer with the policy, and the server's time that came with it. */
const policy = (max, date = null) => (noteServerTime(date, Date.now()), { max_lifetime_days: max });
const serve = (items, max = 90) => {
  api.list.mockResolvedValue(items);
  api.get.mockResolvedValue(policy(max));
};
/** A request that answers when told to. */
const held = (mock) => {
  let answer;
  mock.mockImplementationOnce(() => new Promise((r) => (answer = r)));
  return (v) => answer(v);
};

let stop = () => {};
const follow = () => (stop = followTokens(session.user.id));
beforeEach(() => {
  localStorage.clear();
  vi.clearAllMocks();
  signOn('ada');
});
afterEach(() => stop());

describe('the token store', () => {
  it('loads the tokens and the policy', async () => {
    serve([token('a', 3), token('b', 30)]);
    follow();
    await settle();
    expect(tokens).toMatchObject({ status: 'ready', max: 90 });
    expect(api.list).toHaveBeenCalledOnce();
    expect(shown()).toEqual(['a']);
  });

  it('lists a new token once, when a list with it comes before the answer', async () => {
    serve([token('a', 3)]);
    follow();
    await settle();
    const answer = held(api.post);
    const creating = createToken({ name: 'b' });
    serve([token('b', 30), token('a', 3)]);
    emit({ kind: 'token.updated' });
    await settle();
    answer({ ...token('b', 30), token: 'secret' });
    await creating;
    expect(tokens.items.map((t) => t.id)).toEqual(['b', 'a']);
  });

  it('warns or stops warning after a token is created, edited or revoked', async () => {
    serve([token('a', 3)]);
    follow();
    await settle();
    api.post.mockResolvedValue({ ...token('new', 5), token: 'odk_secret' });
    expect((await createToken({})).secret).toBe('odk_secret');
    expect(JSON.stringify(tokens.items)).not.toContain('odk_secret');
    expect(shown()).toEqual(['a', 'new']);
    api.patch.mockResolvedValue(token('a', 30));
    await setTokenExpiry('a', inDays(30));
    expect(shown()).toEqual(['new']);
    api.delete.mockResolvedValue(null);
    await revokeToken('new');
    expect(shown()).toEqual([]);
  });

  it('remembers a dismissal for that token and expiry', async () => {
    const a = token('a', 3);
    serve([a]);
    follow();
    await settle();
    dismissWarnings();
    expect(shown()).toEqual([]);
    stop();
    follow();
    await settle();
    expect(shown()).toEqual([]);
    api.patch.mockResolvedValue(token('a', 4));
    await setTokenExpiry('a', inDays(4));
    expect(shown()).toEqual(['a']);
  });

  it('a slow list does not bring back a revoked token', async () => {
    serve([token('a', 3)]);
    follow();
    await settle();
    const answer = held(api.list);
    const loading = loadTokens({ force: true });
    api.delete.mockResolvedValue(null);
    serve([]);
    await revokeToken('a');
    answer([token('a', 3)]);
    await loading;
    await settle();
    expect(tokens.items).toEqual([]);
  });

  it('shows nothing of the previous account', async () => {
    serve([token('a', 3)]);
    follow();
    await settle();
    const answer = held(api.list);
    const loading = loadTokens({ force: true });
    stop();
    expect(tokens.items).toEqual([]);
    signOn('bob');
    serve([]);
    follow();
    answer([token('a', 3)]);
    await loading;
    await settle();
    expect(tokens.items).toEqual([]);
  });

  it('shows and loads nothing once another tab switched accounts, or when signed off', async () => {
    serve([token('a', 3)]);
    follow();
    await settle();
    session.switchedTo = { id: 'bob' };
    expect(shown()).toEqual([]);
    api.list.mockClear();
    await loadTokens({ force: true });
    expect(api.list).not.toHaveBeenCalled();
    Object.assign(session, { status: 'anon', user: null, switchedTo: null });
    expect(shown()).toEqual([]);
    await loadTokens({ force: true });
    expect(api.list).not.toHaveBeenCalled();
  });

  it('follows revocations and other expiries made elsewhere', async () => {
    serve([token('a', 3)]);
    follow();
    await settle();
    emit({ kind: 'notification.created' });
    expect(api.list).toHaveBeenCalledTimes(1);
    for (const [i, kind] of ['token.revoked', 'token.updated', 'resync'].entries()) {
      serve([token(kind, 3)]);
      emit({ kind });
      await settle();
      expect(shown()).toEqual([kind]);
      expect(api.list).toHaveBeenCalledTimes(i + 2);
    }
  });

  it('loads the tokens again after a settings change only if it changed the maximum', async () => {
    serve([token('a', 3)], 90);
    follow();
    await settle();
    emit({ kind: 'settings.updated' });
    await settle();
    expect(api.get).toHaveBeenCalledTimes(2);
    expect(api.list).toHaveBeenCalledTimes(1);
    serve([], 30);
    emit({ kind: 'settings.updated' });
    await settle();
    expect(tokens).toMatchObject({ items: [], max: 30 });
    expect(api.list).toHaveBeenCalledTimes(2);
  });

  it('does not keep an old maximum when the settings change during a load', async () => {
    serve([token('a', 3)], 90);
    const answer = held(api.get);
    follow();
    serve([token('a', 3)], 30);
    emit({ kind: 'settings.updated' });
    answer(policy(90));
    await settle();
    expect(tokens.max).toBe(30);
  });

  it('ignores a policy that arrives after the account is gone, or not at all', async () => {
    serve([token('a', 3)], 90);
    follow();
    await settle();
    api.get.mockRejectedValueOnce(new Error('down'));
    emit({ kind: 'settings.updated' });
    await settle();
    expect(tokens).toMatchObject({ status: 'ready', max: 90 });
    const answer = held(api.get);
    emit({ kind: 'settings.updated' });
    stop();
    answer(policy(30));
    await settle();
    expect(tokens).toMatchObject({ owner: null, max: null });
  });

  it("goes by the server's clock when this computer's is wrong", async () => {
    serve([token('a', 3)]);
    const server = Date.now() - 20 * 60_000;
    api.get.mockResolvedValue(policy(30, new Date(server).toUTCString()));
    follow();
    await settle();
    expect(Math.abs(serverNow() - server)).toBeLessThan(5000);
    expect(Math.abs(tokens.now - server)).toBeLessThan(5000);
  });

  it('shows a token as expired the moment it is, even by a clock that is a few seconds slow', async () => {
    vi.useFakeTimers();
    try {
      vi.setSystemTime(new Date('2026-06-01T12:00:00.000Z'));
      serve([token('a', 3), token('b', 5)]);
      follow();
      await vi.advanceTimersByTimeAsync(0);
      expect(shown()).toEqual(['a', 'b']);
      // An administrator expires the first at once; the server is 10 s ahead.
      const server = Date.now() + 10_000;
      const ends = { ...token('b', 5), expires_at: new Date(server + 20_000).toISOString() };
      serve([{ ...token('a', 3), expires_at: new Date(server).toISOString() }, ends]);
      api.get.mockResolvedValue(policy(90, new Date(server).toUTCString()));
      emit({ kind: 'token.revoked' });
      await vi.advanceTimersByTimeAsync(0);
      expect(shown()).toEqual(['b']);
      // The next one ends between two minutes of the clock.
      await vi.advanceTimersByTimeAsync(20_000);
      expect(shown()).toEqual([]);
      stop();
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it('looks again every hour, and moves its clock every minute', async () => {
    vi.useFakeTimers();
    try {
      serve([token('a', 3)]);
      follow();
      await vi.advanceTimersByTimeAsync(0);
      const start = tokens.now;
      await vi.advanceTimersByTimeAsync(59 * 60_000);
      expect(tokens.now).toBe(start + 59 * 60_000);
      expect(api.list).toHaveBeenCalledTimes(1);
      await vi.advanceTimersByTimeAsync(60_000);
      expect(api.list).toHaveBeenCalledTimes(2);
      stop();
      await vi.advanceTimersByTimeAsync(120 * 60_000);
      expect(api.list).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it('keeps what it has when a refresh fails, and says so when there is nothing', async () => {
    api.list.mockRejectedValue(new Error('down'));
    api.get.mockResolvedValue(policy(null));
    follow();
    await settle();
    expect(tokens.status).toBe('error');
    serve([token('a', 3)]);
    await loadTokens();
    api.list.mockRejectedValue(new Error('down'));
    await loadTokens({ force: true });
    expect(tokens.status).toBe('ready');
    expect(shown()).toEqual(['a']);
  });
});
