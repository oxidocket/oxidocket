// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it, vi } from 'vitest';
import { forgetExports, jobView, recallExport, rememberExport, watchJob } from './jobs.js';

describe('remembered exports', () => {
  const store = () => {
    const m = new Map();
    return { getItem: (k) => m.get(k) ?? null, setItem: (k, v) => m.set(k, String(v)), removeItem: (k) => m.delete(k), m };
  };
  const now = Date.parse('2026-12-01T10:00:00Z');

  it('keeps the latest export per user and key across visits', () => {
    const s = store();
    rememberExport(s, 'u1', 'instance', { job_id: 'j1', download_url: '/d/j1' });
    expect(recallExport(s, 'u1', 'instance', now)).toEqual({ job_id: 'j1', download_url: '/d/j1' });
    expect(recallExport(s, 'u2', 'instance', now)).toBeNull();
  });

  it('forgets an export once its archive has expired', () => {
    const s = store();
    rememberExport(s, 'u1', 'instance', { job_id: 'j1', download_url: '/d/j1', expires_at: '2026-12-01T09:00:00Z' });
    expect(recallExport(s, 'u1', 'instance', now)).toBeNull();
    expect(s.m.size).toBe(0);
  });

  it('forgets every export of a user who signs out (shared computers)', () => {
    const s = store();
    Object.defineProperty(s, 'length', { get: () => s.m.size });
    s.key = (i) => [...s.m.keys()][i] ?? null;
    rememberExport(s, 'u1', 'instance', { job_id: 'a' });
    rememberExport(s, 'u1', 'project-p', { job_id: 'b' });
    rememberExport(s, 'u2', 'instance', { job_id: 'c' });
    s.m.set('other', 'x');
    forgetExports(s, 'u1');
    expect([...s.m.keys()].sort()).toEqual(['other', 'oxidocket.export.u2.instance']);
    expect(() => forgetExports(null, 'u1')).not.toThrow();
  });

  it('forgets on request and survives blocked storage', () => {
    const s = store();
    rememberExport(s, 'u1', 'p', { job_id: 'j' });
    rememberExport(s, 'u1', 'p', null);
    expect(recallExport(s, 'u1', 'p', now)).toBeNull();
    const blocked = {
      getItem: () => {
        throw new Error('blocked');
      },
      setItem: () => {
        throw new Error('blocked');
      },
      removeItem() {},
    };
    expect(() => rememberExport(blocked, 'u1', 'p', { job_id: 'j' })).not.toThrow();
    expect(recallExport(blocked, 'u1', 'p', now)).toBeNull();
    expect(recallExport(null, 'u1', 'p', now)).toBeNull();
    expect(() => rememberExport(null, 'u1', 'p', { job_id: 'j' })).not.toThrow();
  });
});

describe('job progress', () => {
  it('describes each state in words, with a percentage while running', () => {
    expect(jobView({ status: 'queued', progress: 0 })).toEqual({ state: 'queued', percent: null, text: 'Queued: starting in a moment…', done: false });
    expect(jobView({ status: 'queued', progress: 0, waiting_for: 'portability.export 0192 (40% done)' })).toEqual({
      state: 'queued',
      percent: null,
      text: 'Waiting for an export to finish (40% done)',
      done: false,
    });
    // Other forms are display text, shown as they come.
    expect(jobView({ status: 'queued', waiting_for: '2 other export/import job(s)' }).text).toBe('Waiting for 2 other export/import job(s)');
    expect(jobView({ status: 'running', progress: 0.42 })).toMatchObject({ state: 'running', percent: 42, text: 'Working… 42%' });
    expect(jobView({ status: 'running', progress: 0 })).toMatchObject({ percent: 0, text: 'Working…' });
    expect(jobView({ status: 'succeeded', progress: 1 })).toMatchObject({ state: 'succeeded', percent: 100, done: true });
    expect(jobView({ status: 'failed', last_error: 'issues.ndjson line 3: bad' })).toMatchObject({ state: 'failed', text: 'issues.ndjson line 3: bad', done: true });
    expect(jobView({ status: 'cancelled' })).toMatchObject({ state: 'cancelled', done: true });
  });

  it('polls a job until it finishes, backing off while it waits', async () => {
    vi.useFakeTimers();
    try {
      const states = [{ status: 'queued', progress: 0 }, { status: 'running', progress: 0.5 }, { status: 'succeeded', progress: 1, result: { ok: 1 } }];
      const api = { get: vi.fn(async () => states.shift()) };
      const seen = [];
      const done = watchJob({ api, id: 'j1', onUpdate: (j) => seen.push(j.status), interval: 100 });
      await vi.advanceTimersByTimeAsync(1000);
      const job = await done.promise;
      expect(seen).toEqual(['queued', 'running', 'succeeded']);
      expect(job.result).toEqual({ ok: 1 });
      expect(api.get).toHaveBeenCalledWith('/jobs/j1', expect.anything());
    } finally {
      vi.useRealTimers();
    }
  });

  it('can be stopped, and keeps going through a passing network error', async () => {
    vi.useFakeTimers();
    try {
      let n = 0;
      const api = { get: vi.fn(async () => (++n === 1 ? Promise.reject(Object.assign(new Error('net'), { status: 0 })) : { status: 'running', progress: 0.1 })) };
      const seen = [];
      const w = watchJob({ api, id: 'j1', onUpdate: (j) => seen.push(j.status), interval: 100 });
      await vi.advanceTimersByTimeAsync(500);
      expect(seen.length).toBeGreaterThan(0);
      w.stop();
      const calls = api.get.mock.calls.length;
      await vi.advanceTimersByTimeAsync(2000);
      expect(api.get.mock.calls.length).toBe(calls);
    } finally {
      vi.useRealTimers();
    }
  });

  it('gives up on a job that is gone', async () => {
    const api = { get: vi.fn(async () => Promise.reject(Object.assign(new Error('Not Found'), { status: 404 }))) };
    const w = watchJob({ api, id: 'j1', onUpdate: () => {}, interval: 10 });
    await expect(w.promise).rejects.toMatchObject({ status: 404 });
  });
});
