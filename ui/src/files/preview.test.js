// SPDX-License-Identifier: MPL-2.0

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { api, ApiError } from '../lib/api.js';
import { live, liveState } from '../state/live.svelte.js';
import { followPreview, shownFor } from './preview.js';

const answer = (state, more = {}) => ({ state, reason: null, content_url: null, size_bytes: null, truncated: false, retry_at: null, ...more });
const ready = answer('ready', { content_url: '/api/v1/attachments/a/preview/content', size_bytes: 9 });

/** What the server says from now on: one answer, or an error. */
let says;
let topics;
let shown;
let stop;
const asked = () => [...api.get.mock.calls.map(() => 'GET'), ...api.post.mock.calls.map(() => 'POST')];
const reply = async () => {
  if (says instanceof Error) throw says;
  return says;
};
const follow = async () => {
  stop = followPreview('a', (s) => shown.push(s));
  await vi.advanceTimersByTimeAsync(0);
};
const event = async (kind, data) => {
  topics.forEach((t) => t.handler({ kind, data }));
  await vi.advanceTimersByTimeAsync(0);
};

beforeEach(() => {
  vi.useFakeTimers({ now: Date.parse('2026-01-01T00:00:00Z') });
  shown = [];
  topics = new Set();
  vi.spyOn(api, 'get').mockImplementation(reply);
  vi.spyOn(api, 'post').mockImplementation(reply);
  vi.spyOn(live, 'subscribe').mockImplementation((names, handler) => {
    const sub = { names, handler };
    topics.add(sub);
    return () => topics.delete(sub);
  });
  liveState.status = 'live';
});
afterEach(() => {
  stop?.();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('shownFor', () => {
  it('has something for every state', () => {
    expect(shownFor(ready)).toEqual({ kind: 'ready', url: ready.content_url, cut: false, incomplete: true });
    expect(shownFor({ ...ready, truncated: true }).cut).toBe(true);
    expect(shownFor({ ...ready, incomplete: true }).incomplete).toBe(true);
    expect(shownFor({ ...ready, incomplete: false }).incomplete).toBe(false);
    // A server that does not say it yet: every converted one may be. A PDF is its own preview.
    expect(shownFor({ ...ready, content_url: '/api/v1/attachments/a/content' }).incomplete).toBe(false);
    for (const state of ['none', 'no_converter', 'something new']) expect(shownFor(answer(state))).toEqual({ kind: 'none' });
    for (const state of ['available', 'waiting', 'converting']) expect(shownFor(answer(state)).kind).toBe('busy');
    expect(shownFor(answer('too_large'))).toEqual({ kind: 'failed', note: 'This file is too large for a preview.' });
  });

  it('gives the reason of a failure in words, and takes an unknown one for unreadable', () => {
    const note = (reason) => shownFor(answer('failed', { reason })).note;
    const reasons = ['unreadable', 'timeout', 'out_of_memory', 'result_too_large', 'unavailable'];
    expect(new Set(reasons.map(note)).size).toBe(5);
    for (const reason of ['constructor', 'new', null]) expect(note(reason)).toBe(note('unreadable'));
  });
});

describe('followPreview', () => {
  it('shows a PDF at once and asks for nothing more', async () => {
    says = ready;
    await follow();
    await vi.advanceTimersByTimeAsync(1e6);
    expect(shown).toEqual([shownFor(ready)]);
    expect([asked(), topics.size]).toEqual([['GET'], 0]);
    expect(api.get).toHaveBeenCalledWith('/attachments/a/preview');
  });

  it('asks for a conversion, follows it and shows the result', async () => {
    api.get.mockResolvedValueOnce(answer('available'));
    says = answer('waiting');
    await follow();
    expect(asked()).toEqual(['GET', 'POST']);
    expect([...topics].map((t) => t.names)).toEqual([['attachment:a']]);
    await event('attachment.preview', { attachment_id: 'a', state: 'converting', reason: null });
    expect(shown.at(-1).note).toBe('Preparing the preview…');
    says = ready;
    await event('attachment.preview', { attachment_id: 'a', state: 'ready', reason: null });
    expect(shown.at(-1).kind).toBe('ready');
    expect(topics.size).toBe(0);
  });

  it('looks by itself, often without a stream and rarely with one', async () => {
    says = answer('converting');
    await follow();
    // What happened before the stream had the topic was not heard.
    await vi.advanceTimersByTimeAsync(2000);
    expect(asked()).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(29_000);
    expect(asked()).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(1000);
    expect(asked()).toHaveLength(3);
    liveState.status = 'reconnecting';
    await event('resync');
    await vi.advanceTimersByTimeAsync(5000);
    expect(asked()).toHaveLength(5);
  });

  it('leaves a stream that was refused, so that the rest of the page gets it back', async () => {
    says = answer('waiting');
    await follow();
    says = new Promise(() => {});
    await event('revoked');
    // At once, and not only when the answer comes.
    expect(topics.size).toBe(0);
  });

  it('asks once when the stream is refused, and goes on without it', async () => {
    says = answer('waiting');
    await follow();
    // Another file of the page may have been the reason: this one is still there.
    await event('revoked');
    expect(asked()).toHaveLength(2);
    expect(topics.size).toBe(0);
    await vi.advanceTimersByTimeAsync(4900);
    expect(asked()).toHaveLength(2);
    await vi.advanceTimersByTimeAsync(100);
    expect(asked()).toHaveLength(3);
    expect(topics.size).toBe(0);
    says = new ApiError(404, {});
    await vi.advanceTimersByTimeAsync(5000);
    expect(shown.at(-1)).toEqual({ kind: 'gone' });
    await vi.advanceTimersByTimeAsync(600_000);
    expect(asked()).toHaveLength(4);
  });

  it('knows a file that is gone, and asks for signing on', async () => {
    says = new ApiError(404, {});
    await follow();
    expect(shown).toEqual([{ kind: 'gone' }]);
    stop();
    says = new ApiError(401, {});
    await follow();
    expect(shown.at(-1)).toMatchObject({ kind: 'failed', again: true });
  });

  it('tries again after the time the server gives, and not before', async () => {
    says = answer('failed', { reason: 'unavailable', retry_at: '2026-01-01T00:02:00Z' });
    await follow();
    await vi.advanceTimersByTimeAsync(119_000);
    expect(asked()).toEqual(['GET']);
    says = answer('waiting');
    await vi.advanceTimersByTimeAsync(1000);
    expect(asked()).toEqual(['GET', 'POST']);
    expect(shown.at(-1).kind).toBe('busy');
  });

  it('waits a whole day in silence, and promises nothing, when the server says so', async () => {
    says = answer('failed', { reason: 'unavailable', retry_at: '2026-01-02T00:00:00Z' });
    await follow();
    expect(shown).toEqual([{ kind: 'failed', note: 'There is no preview at the moment. Download the file to see it.' }]);
    expect(topics.size).toBe(0);
    await vi.advanceTimersByTimeAsync(86_399_000);
    expect(asked()).toEqual(['GET']);
    says = ready;
    await vi.advanceTimersByTimeAsync(1000);
    expect(asked()).toEqual(['GET', 'POST']);
    expect(shown.at(-1).kind).toBe('ready');
  });

  it('asks less and less when its clock is ahead of the server', async () => {
    says = answer('failed', { reason: 'unavailable', retry_at: '2025-12-31T00:00:00Z' });
    await follow();
    await vi.advanceTimersByTimeAsync(86_400_000);
    expect(api.post.mock.calls.length).toBeLessThan(15);
  });

  it('does not press a server that is of two minds', async () => {
    says = answer('available');
    await follow();
    await vi.advanceTimersByTimeAsync(4999);
    expect(asked()).toEqual(['GET', 'POST']);
    says = answer('failed', { reason: 'unavailable', retry_at: '2020-01-01T00:00:00Z' });
    await vi.advanceTimersByTimeAsync(1);
    await vi.advanceTimersByTimeAsync(20_000);
    expect(api.post).toHaveBeenCalledTimes(2);
  });

  it('leaves final failures alone', async () => {
    says = answer('failed', { reason: 'timeout' });
    await follow();
    await vi.advanceTimersByTimeAsync(1e7);
    expect(asked()).toEqual(['GET']);
  });

  it('comes back by itself after a broken connection', async () => {
    says = new ApiError(0, {});
    await follow();
    expect(shown.at(-1)).toMatchObject({ kind: 'failed', again: true });
    says = ready;
    await vi.advanceTimersByTimeAsync(5000);
    expect(shown.at(-1).kind).toBe('ready');
  });

  it('shows only the card to someone who may not ask', async () => {
    api.get.mockResolvedValueOnce(answer('available'));
    says = new ApiError(403, {});
    await follow();
    await vi.advanceTimersByTimeAsync(1e6);
    expect(shown.at(-1)).toEqual({ kind: 'none' });
    expect(asked()).toEqual(['GET', 'POST']);
  });

  it('says nothing and asks nothing after it stopped', async () => {
    says = answer('waiting');
    await follow();
    const before = [shown.length, asked().length];
    stop();
    await vi.advanceTimersByTimeAsync(1e6);
    expect([shown.length, asked().length, topics.size]).toEqual([...before, 0]);
  });

  it('believes the last answer when an old one comes late', async () => {
    says = answer('converting');
    await follow();
    let late;
    api.get.mockReturnValueOnce(new Promise((resolve) => (late = resolve)));
    await event('resync');
    says = ready;
    await event('attachment.preview', { state: 'ready' });
    late(answer('waiting'));
    await vi.advanceTimersByTimeAsync(0);
    expect(shown.at(-1).kind).toBe('ready');
    expect(topics.size).toBe(0);
  });
});
