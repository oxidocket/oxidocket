// SPDX-License-Identifier: MPL-2.0

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { createAnnouncer } from './announce.js';

describe('createAnnouncer', () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it('says a lone update as it is, after a short pause', () => {
    const out = [];
    const a = createAnnouncer({ set: (t) => out.push(t), delay: 1000 });
    a.say('Ada changed status of OXI-1', 'Ada');
    expect(out).toEqual([]);
    vi.advanceTimersByTime(1000);
    expect(out).toEqual(['Ada changed status of OXI-1']);
  });

  it('sums up a burst instead of reading every change', () => {
    const out = [];
    const a = createAnnouncer({ set: (t) => out.push(t), delay: 1000 });
    a.say('Ada changed status of OXI-1', 'Ada');
    vi.advanceTimersByTime(400);
    a.say('Ada changed priority of OXI-2', 'Ada');
    a.say('Grace created OXI-9', 'Grace');
    a.say('Ada changed labels of OXI-3', 'Ada');
    vi.advanceTimersByTime(1000);
    expect(out).toEqual(['4 updates by Ada and Grace']);
  });

  it('caps how often it speaks during a long stream', () => {
    const out = [];
    const a = createAnnouncer({ set: (t) => out.push(t), delay: 1000, maxWait: 3000 });
    for (let i = 0; i < 10; i++) {
      a.say(`Ada changed OXI-${i}`, 'Ada');
      vi.advanceTimersByTime(500);
    }
    vi.advanceTimersByTime(1000);
    expect(out.length).toBeLessThanOrEqual(3);
    expect(out[0]).toMatch(/updates by Ada/);
  });

  it('names many people briefly', () => {
    const out = [];
    const a = createAnnouncer({ set: (t) => out.push(t), delay: 10 });
    for (const who of ['Ada', 'Grace', 'Alan', 'Ken']) a.say('x', who);
    vi.advanceTimersByTime(10);
    expect(out).toEqual(['4 updates by Ada, Grace and 2 others']);
  });
});
