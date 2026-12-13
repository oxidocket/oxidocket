// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it, vi } from 'vitest';
import { createPrefetcher, issuePaths } from './prefetch.js';

describe('createPrefetcher', () => {
  it('hands a started request to the first taker, once', async () => {
    const get = vi.fn(async (p) => `body of ${p}`);
    const pf = createPrefetcher({ get });
    pf.prefetch('/a');
    expect(get).toHaveBeenCalledTimes(1);
    expect(await pf.take('/a')).toBe('body of /a');
    expect(pf.take('/a')).toBeNull();
  });

  it('ignores stale or unknown prefetches', () => {
    let now = 0;
    const pf = createPrefetcher({ get: async () => 1, now: () => now, ttl: 1000 });
    pf.prefetch('/a');
    now = 1500;
    expect(pf.take('/a')).toBeNull();
    expect(pf.take('/b')).toBeNull();
  });

  it('never leaves an unhandled rejection behind when nobody takes it', async () => {
    const pf = createPrefetcher({ get: async () => Promise.reject(new Error('gone')) });
    pf.prefetch('/a');
    await new Promise((r) => setTimeout(r, 0));
    await expect(pf.take('/a')).rejects.toThrow('gone');
  });
});

describe('issuePaths', () => {
  it('builds the section URLs for an issue', () => {
    expect(issuePaths('OXI-4')).toEqual({
      activity: '/issues/OXI-4/activity?limit=200',
      links: '/issues/OXI-4/links',
      watchers: '/issues/OXI-4/watchers',
      children: '/projects/OXI/issues?parent=OXI-4&limit=200',
    });
  });
});
