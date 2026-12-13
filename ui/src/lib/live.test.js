// SPDX-License-Identifier: MPL-2.0

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { backoffDelay, createLive, sseParser } from './live.js';

describe('sseParser', () => {
  it('parses named events across chunk boundaries and ignores comments', () => {
    const feed = sseParser();
    expect(feed('event: ready\ndata: {"a"')).toEqual([]);
    expect(feed(':1}\n\n: heartbeat\n\nevent: issue.updated\r\ndata: x\r\ndata: y\r\n\r\n')).toEqual([
      { event: 'ready', data: '{"a":1}' },
      { event: 'issue.updated', data: 'x\ny' },
    ]);
  });
});

describe('backoffDelay', () => {
  it('grows exponentially with jitter and a cap', () => {
    expect(backoffDelay(0, { random: () => 1 })).toBe(1000);
    expect(backoffDelay(0, { random: () => 0 })).toBe(500);
    expect(backoffDelay(3, { random: () => 1 })).toBe(8000);
    expect(backoffDelay(20, { random: () => 1 })).toBe(30000);
  });
});

/** A fake server: each fetch gets a controllable stream. */
function fakeServer() {
  const conns = [];
  const fetch = vi.fn(async (url, init) => {
    const topics = decodeURIComponent(new URL(url, 'http://x').searchParams.get('topics'));
    let controller;
    const body = new ReadableStream({ start: (c) => (controller = c) }).pipeThrough(new TextEncoderStream());
    const conn = {
      topics,
      status: 200,
      aborted: false,
      send(event, data) {
        controller.enqueue(`event: ${event}\ndata: ${JSON.stringify(data)}\n\n`);
      },
      event(topic, kind, data, id) {
        this.send(kind, { id, topic, kind, data });
      },
      end() {
        controller.close();
      },
    };
    init.signal.addEventListener('abort', () => {
      conn.aborted = true;
      try {
        controller.error(new DOMException('aborted', 'AbortError'));
      } catch {
        /* closed */
      }
    });
    conns.push(conn);
    if (fetch.nextStatus) {
      const status = fetch.nextStatus;
      fetch.nextStatus = 0;
      return { ok: false, status, body: null };
    }
    return { ok: true, status: 200, body };
  });
  return { fetch, conns, last: () => conns[conns.length - 1] };
}

const flush = () => vi.advanceTimersByTimeAsync(30);

describe('createLive', () => {
  let srv;
  let live;
  let statuses;
  beforeEach(() => {
    vi.useFakeTimers();
    srv = fakeServer();
    statuses = [];
    live = createLive({ fetch: srv.fetch, random: () => 1, onStatus: (s) => statuses.push(s) });
  });
  afterEach(() => {
    live.close();
    vi.useRealTimers();
  });

  it('shares one stream and routes events by topic', async () => {
    const a = vi.fn();
    const b = vi.fn();
    live.subscribe(['project:p1'], a);
    live.subscribe(['issue:i1'], b);
    await flush();
    expect(srv.fetch).toHaveBeenCalledTimes(1);
    const c = srv.last();
    expect(c.topics).toBe('issue:i1,project:p1');
    c.send('ready', { topics: [] });
    c.event('project:p1', 'issue.updated', { id: 'i1', fields: ['status'] });
    c.event('issue:i1', 'issue.updated', { id: 'i1', fields: ['status'] });
    await flush();
    expect(live.status).toBe('live');
    expect(a).toHaveBeenCalledWith(expect.objectContaining({ id: null, topic: 'project:p1', kind: 'issue.updated', data: { id: 'i1', fields: ['status'] } }));
    expect(a).toHaveBeenCalledTimes(1);
    expect(b).toHaveBeenCalledTimes(1);
  });

  it('delivers an event published on two followed topics once', async () => {
    const h = vi.fn();
    live.subscribe(['project:p1', 'issue:i1'], h);
    await flush();
    const c = srv.last();
    c.send('ready', {});
    c.event('issue:i1', 'comment.created', { id: 'c1' }, 'ev-1');
    c.event('project:p1', 'comment.created', { id: 'c1' }, 'ev-1');
    await flush();
    expect(h).toHaveBeenCalledTimes(1);
    expect(h.mock.calls[0][0].id).toBe('ev-1');
  });

  it('delivers two identical changes in a row: they are different events', async () => {
    const h = vi.fn();
    live.subscribe(['project:p1'], h);
    await flush();
    const c = srv.last();
    c.send('ready', {});
    const change = { id: 'i1', key: 'OXI-1', fields: ['priority'], actor_id: 'ada' };
    c.event('project:p1', 'issue.updated', change, 'ev-1');
    c.event('project:p1', 'issue.updated', change, 'ev-2');
    c.event('project:p1', 'issue.updated', change);
    c.event('project:p1', 'issue.updated', change);
    await flush();
    expect(h).toHaveBeenCalledTimes(4);
  });

  it('switches topics without a gap: the old stream closes only when the new one is ready', async () => {
    const list = vi.fn();
    live.subscribe(['project:p1'], list);
    await flush();
    const first = srv.last();
    first.send('ready', {});
    await flush();
    const stop = live.subscribe(['issue:i9'], () => {});
    await flush();
    const second = srv.last();
    expect(second.topics).toBe('issue:i9,project:p1');
    expect(first.aborted).toBe(false);
    first.event('project:p1', 'issue.created', { id: 'x' });
    await flush();
    second.send('ready', {});
    await flush();
    expect(first.aborted).toBe(true);
    expect(list).toHaveBeenCalledTimes(1); // and no resync: nothing was missed
    expect(list.mock.calls.some(([e]) => e.kind === 'resync')).toBe(false);
    stop();
    await flush();
    expect(srv.last().topics).toBe('project:p1');
  });

  it('reconnects with backoff after the stream drops, then asks consumers to resync', async () => {
    const h = vi.fn();
    live.subscribe(['project:p1'], h);
    await flush();
    srv.last().send('ready', {});
    await flush();
    srv.last().end();
    await flush();
    expect(live.status).toBe('reconnecting');
    expect(srv.fetch).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1000);
    expect(srv.fetch).toHaveBeenCalledTimes(2);
    srv.last().send('ready', {});
    await flush();
    expect(live.status).toBe('live');
    expect(h).toHaveBeenCalledWith({ kind: 'resync' });
  });

  it('backs off further on repeated failures', async () => {
    live.subscribe(['project:p1'], () => {});
    srv.fetch.nextStatus = 503;
    await flush();
    srv.fetch.nextStatus = 503;
    await vi.advanceTimersByTimeAsync(1000);
    expect(srv.fetch).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(1500);
    expect(srv.fetch).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(600);
    expect(srv.fetch).toHaveBeenCalledTimes(3);
  });

  it('reconnects soon after a server shutdown', async () => {
    const h = vi.fn();
    live.subscribe(['project:p1'], h);
    await flush();
    srv.last().send('ready', {});
    srv.last().send('shutdown', {});
    await flush();
    await vi.advanceTimersByTimeAsync(1500);
    expect(srv.fetch).toHaveBeenCalledTimes(2);
  });

  it('forwards server resync', async () => {
    const h = vi.fn();
    live.subscribe(['project:p1'], h);
    await flush();
    srv.last().send('ready', {});
    srv.last().send('resync', { missed: 12 });
    await flush();
    expect(h).toHaveBeenCalledWith({ kind: 'resync' });
  });

  it('stops on revoked until the topics change', async () => {
    const h = vi.fn();
    live.subscribe(['project:p1'], h);
    await flush();
    srv.last().send('ready', {});
    srv.last().send('revoked', { reason: 'gone' });
    await flush();
    expect(live.status).toBe('revoked');
    expect(h).toHaveBeenCalledWith({ kind: 'revoked', data: { reason: 'gone' } });
    await vi.advanceTimersByTimeAsync(60000);
    expect(srv.fetch).toHaveBeenCalledTimes(1);
    live.subscribe(['project:p2'], () => {});
    await flush();
    expect(srv.fetch).toHaveBeenCalledTimes(2);
  });

  it('after a revoke, resyncs everyone once a topic change brings it back', async () => {
    const list = vi.fn();
    live.subscribe(['project:p1'], list);
    const stopDetail = live.subscribe(['issue:i1'], () => {});
    await flush();
    srv.last().send('ready', {});
    srv.last().send('revoked', { reason: 'issue deleted' });
    await flush();
    stopDetail(); // the detail view drops the deleted issue's topic
    await flush();
    expect(srv.last().topics).toBe('project:p1');
    srv.last().send('ready', {});
    await flush();
    expect(live.status).toBe('live');
    expect(list).toHaveBeenCalledWith({ kind: 'resync' });
  });

  it('stops instead of retrying when a topic is refused at connect', async () => {
    const h = vi.fn();
    srv.fetch.nextStatus = 404;
    live.subscribe(['issue:gone'], h);
    await flush();
    expect(live.status).toBe('revoked');
    expect(h).toHaveBeenCalledWith({ kind: 'revoked', data: { status: 404 } });
    await vi.advanceTimersByTimeAsync(60000);
    expect(srv.fetch).toHaveBeenCalledTimes(1);
  });

  it('stops and reports a 401 as a lost session', async () => {
    const onUnauthorized = vi.fn();
    live.close();
    live = createLive({ fetch: srv.fetch, onUnauthorized });
    srv.fetch.nextStatus = 401;
    live.subscribe(['project:p1'], () => {});
    await flush();
    expect(onUnauthorized).toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(60000);
    expect(srv.fetch).toHaveBeenCalledTimes(1);
  });

  it('resumes after signing in again, and resyncs', async () => {
    const h = vi.fn();
    srv.fetch.nextStatus = 401;
    live.subscribe(['project:p1'], h);
    await flush();
    expect(live.status).toBe('revoked');
    live.resume();
    await flush();
    expect(srv.fetch).toHaveBeenCalledTimes(2);
    srv.last().send('ready', {});
    await flush();
    expect(live.status).toBe('live');
    expect(h).toHaveBeenCalledWith({ kind: 'resync' });
  });

  it('closes the stream when nobody listens', async () => {
    const stop = live.subscribe(['project:p1'], () => {});
    await flush();
    const c = srv.last();
    stop();
    await flush();
    expect(c.aborted).toBe(true);
    expect(live.status).toBe('idle');
  });

  it('isolates a failing handler', async () => {
    const good = vi.fn();
    const err = vi.spyOn(console, 'error').mockImplementation(() => {});
    live.subscribe(['project:p1'], () => {
      throw new Error('boom');
    });
    live.subscribe(['project:p1'], good);
    await flush();
    srv.last().send('ready', {});
    srv.last().event('project:p1', 'issue.created', { id: 'a' });
    await flush();
    expect(good).toHaveBeenCalled();
    err.mockRestore();
  });
});
