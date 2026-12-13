// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it, vi } from 'vitest';
import { patiently } from './retry.js';

const busy = (retryAfter) => Object.assign(new Error('busy'), { status: 429, retryAfter });

describe('patiently', () => {
  it('waits as long as Retry-After asks, then tries again', async () => {
    const waits = [];
    const fn = vi.fn().mockRejectedValueOnce(busy(2)).mockResolvedValueOnce('ok');
    const onWait = vi.fn();
    await expect(patiently(fn, { sleep: async (ms) => waits.push(ms), onWait })).resolves.toBe('ok');
    expect(waits).toEqual([2000]);
    expect(onWait).toHaveBeenCalledWith(2000);
  });

  it('backs off on its own without Retry-After, and caps the wait', async () => {
    const waits = [];
    const fn = vi.fn().mockRejectedValueOnce(busy(null)).mockRejectedValueOnce(busy(null)).mockRejectedValueOnce(busy(600)).mockResolvedValueOnce('ok');
    await patiently(fn, { sleep: async (ms) => waits.push(ms), random: () => 1 });
    expect(waits).toEqual([500, 1000, 10000]);
  });

  it('gives up after a few tries and passes other errors through at once', async () => {
    const sleep = vi.fn(async () => {});
    await expect(patiently(() => Promise.reject(busy(1)), { sleep, attempts: 3 })).rejects.toMatchObject({ status: 429 });
    expect(sleep).toHaveBeenCalledTimes(2);
    const bad = Object.assign(new Error('bad'), { status: 422 });
    sleep.mockClear();
    await expect(patiently(() => Promise.reject(bad), { sleep })).rejects.toBe(bad);
    expect(sleep).not.toHaveBeenCalled();
  });

  it('stops waiting when aborted', async () => {
    const ctrl = new AbortController();
    const fn = vi.fn(() => Promise.reject(busy(5)));
    const run = patiently(fn, { signal: ctrl.signal, sleep: async () => ctrl.abort() });
    await expect(run).rejects.toMatchObject({ name: 'AbortError' });
    expect(fn).toHaveBeenCalledTimes(1);
  });
});
