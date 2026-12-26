// SPDX-License-Identifier: MPL-2.0

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../lib/api.js', async (original) => {
  const real = await original();
  return { ...real, api: { get: vi.fn(), post: vi.fn() } };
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
const { forgetPerson } = await import('../lib/forget.js');
const { followNotifications, markAllRead, notifications } = await import('./notifications.svelte.js');

const created = () => emit({ kind: 'notification.created', data: { id: 'n' } });
const pass = (ms) => vi.advanceTimersByTimeAsync(ms);
let stop;

beforeEach(async () => {
  vi.useFakeTimers();
  api.get.mockReset().mockResolvedValue({ unread: 0 });
  stop = followNotifications('u1');
  await pass(0);
  Object.assign(notifications, { rev: 0, arrived: 0 });
  api.get.mockClear();
});
afterEach(() => {
  stop();
  vi.useRealTimers();
});

describe('the badge', () => {
  it('asks once at once and once after a pause, however much arrives', async () => {
    api.get.mockResolvedValue({ unread: 7 });
    created();
    await pass(0);
    expect(notifications).toMatchObject({ unread: 7, rev: 1, arrived: 1 });
    api.get.mockResolvedValue({ unread: 1000 });
    for (let n = 0; n < 500; n++) created();
    await pass(1900);
    expect(api.get).toHaveBeenCalledTimes(1);
    await pass(200);
    expect(notifications).toMatchObject({ unread: 1000, rev: 2, arrived: 2 });
    await pass(10_000);
    expect(api.get).toHaveBeenCalledTimes(2);
  });

  it('announces nothing when something was only read elsewhere', async () => {
    emit({ kind: 'notifications.read', data: { ids: null } });
    await pass(0);
    expect(notifications).toMatchObject({ rev: 1, arrived: 0 });
  });

  it('waits for a slow answer before it asks again', async () => {
    let answer;
    api.get.mockImplementationOnce(() => new Promise((r) => (answer = r)));
    created();
    created();
    await pass(9000);
    expect(api.get).toHaveBeenCalledTimes(1);
    answer({ unread: 3 });
    await pass(0);
    expect(notifications.unread).toBe(3);
    await pass(2100);
    expect(api.get).toHaveBeenCalledTimes(2);
  });

  it('ignores a count from before everything was marked read', async () => {
    let answer;
    api.get.mockImplementationOnce(() => new Promise((r) => (answer = r)));
    api.post.mockResolvedValue({ marked: 3, unread: 0 });
    created();
    await markAllRead();
    answer({ unread: 3 });
    await pass(0);
    expect(notifications.unread).toBe(0);
  });

  it('asks nothing more for someone who left', async () => {
    api.post.mockResolvedValue({ marked: 4, unread: null });
    await markAllRead();
    await markAllRead();
    forgetPerson();
    await pass(5000);
    expect(api.get).not.toHaveBeenCalled();
  });

  it('keeps its number when the server could not count', async () => {
    notifications.unread = 4;
    api.post.mockResolvedValue({ marked: 4, unread: null });
    await markAllRead();
    expect(notifications.unread).toBe(0);
    // It asks again a little later.
    api.get.mockResolvedValue({ unread: 2 });
    await pass(2100);
    expect(notifications.unread).toBe(2);
    api.get.mockRejectedValue(new Error('503'));
    notifications.unread = 5;
    created();
    await pass(0);
    expect(notifications.unread).toBe(5);
  });
});
