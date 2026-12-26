// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { clockOffset, noteServerTime, serverNow } from './clock.js';

describe("the server's clock", () => {
  const now = Date.parse('2026-06-01T12:00:00Z');
  const header = (t) => new Date(t).toUTCString();
  it('is how far this computer is off, from the Date header', () => {
    expect(clockOffset(header(now - 10 * 60_000), now, now)).toBe(-10 * 60_000 + 1000);
    expect(clockOffset(header(now + 3 * 36e5), now, now)).toBe(3 * 36e5);
  });
  it('notices a clock that is only seconds slow', () => {
    expect(clockOffset(header(now + 12_000), now - 200, now)).toBe(12_000);
  });
  it('does not take the time a response needs, or the missing milliseconds, for a wrong clock', () => {
    expect(clockOffset(header(now - 20_000), now - 20_000, now)).toBe(0);
    expect(clockOffset(header(now + 900), now + 850, now + 950)).toBe(0);
    for (const none of [null, undefined, '', 'soon']) expect(clockOffset(none, now, now)).toBe(0);
  });
  it('stays known when an answer does not say it', () => {
    const ahead = () => Math.round((serverNow() - Date.now()) / 60_000);
    noteServerTime(header(Date.now() + 36e5), Date.now());
    for (const none of [null, undefined, '']) noteServerTime(none, Date.now());
    expect(ahead()).toBe(60);
    noteServerTime(header(Date.now()), Date.now());
    expect(ahead()).toBe(0);
  });
});
