// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { connectionAfter, isRetryable } from './connection.js';

describe('retrying failed saves', () => {
  it('offers a retry when trying again may work', () => {
    expect(isRetryable({ status: 0 })).toBe(true); // network
    expect(isRetryable({ status: 502 })).toBe(true);
    expect(isRetryable({ status: 429 })).toBe(true);
  });
  it('not when the same request would fail the same way', () => {
    for (const status of [400, 403, 404, 409, 422]) expect(isRetryable({ status }), status).toBe(false);
    expect(isRetryable({ status: 503, maintenance: true })).toBe(false); // maintenance has its own notice
    expect(isRetryable({ status: 0, blocked: true })).toBe(false); // refused before sending (account switched)
    expect(isRetryable(null)).toBe(false);
  });
});

describe('connection state', () => {
  const start = { online: true, unreachable: false };
  it('goes offline with the browser, and back', () => {
    const off = connectionAfter(start, 'offline');
    expect(off).toEqual({ online: false, unreachable: false });
    expect(connectionAfter(off, 'online')).toEqual({ online: true, unreachable: false });
  });
  it('notices the server cannot be reached even when the browser says online, until a request succeeds', () => {
    const down = connectionAfter(start, 'fetch-failed');
    expect(down).toEqual({ online: true, unreachable: true });
    expect(connectionAfter(down, 'online')).toEqual({ online: true, unreachable: true });
    expect(connectionAfter(down, 'fetch-ok')).toEqual(start);
    expect(connectionAfter(start, 'fetch-ok')).toBe(start);
  });
});
