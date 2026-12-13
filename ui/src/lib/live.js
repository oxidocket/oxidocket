// SPDX-License-Identifier: MPL-2.0

// Realtime hub over `GET /api/v1/events/stream` (Server-Sent Events).
//
// One stream per tab, shared by every screen: consumers subscribe to topics
// (`project:<id>`, `issue:<id>`, `user:<id>`) and receive the events whose
// `topic` they asked for. The hub
//   - keeps one connection for the union of wanted topics, and on a topic
//     change opens the new stream before closing the old one (no gap, so no
//     refetch is needed);
//   - reconnects with jittered exponential backoff after errors and after a
//     server `shutdown`, and tells every consumer to `resync` (refetch) once
//     it is back, because events may have been missed meanwhile;
//   - forwards the server's `resync` (buffer overflow) the same way;
//   - stops on `revoked` (access lost) or a 401, until the topics change.
// It reads the stream with fetch rather than EventSource: every server event
// is named, cookies and the 401 status are visible, and it is testable.
//
// Consumers receive `{ id, topic, kind, data, receivedAt }`, or a lifecycle event
// `{ kind: 'resync' | 'revoked' }`. One change published on several topics
// shares its `id`, so a consumer following both an issue and its project
// sees it once; separate changes always arrive, even if identical.

/** Incremental SSE parser: feed text chunks, get complete `{ event, data }` messages. */
export function sseParser() {
  let buffer = '';
  return function feed(chunk) {
    buffer += chunk;
    const out = [];
    let idx;
    // Messages end with a blank line (LF or CRLF).
    while ((idx = buffer.search(/\r?\n\r?\n/)) >= 0) {
      const block = buffer.slice(0, idx);
      buffer = buffer.slice(idx + (buffer[idx] === '\r' ? 4 : 2));
      let event = 'message';
      const data = [];
      for (const line of block.split(/\r?\n/)) {
        if (!line || line.startsWith(':')) continue;
        const colon = line.indexOf(':');
        const field = colon < 0 ? line : line.slice(0, colon);
        let value = colon < 0 ? '' : line.slice(colon + 1);
        if (value.startsWith(' ')) value = value.slice(1);
        if (field === 'event') event = value;
        else if (field === 'data') data.push(value);
      }
      if (data.length || event !== 'message') out.push({ event, data: data.join('\n') });
    }
    return out;
  };
}

/** Jittered exponential backoff: 1s, 2s, 4s … capped, each scaled by 0.5–1. */
export function backoffDelay(attempt, { base = 1000, max = 30000, random = Math.random } = {}) {
  return Math.round(Math.min(max, base * 2 ** attempt) * (0.5 + random() / 2));
}

const DEDUPE_MS = 3000;

/**
 * @param {{ url?: string, fetch?: typeof fetch, setTimeout?: typeof setTimeout, clearTimeout?: typeof clearTimeout,
 *           random?: () => number, now?: () => number, onStatus?: (s: string) => void, onUnauthorized?: () => void,
 *           debounce?: number }} [opts]
 */
export function createLive(opts = {}) {
  const {
    url = '/api/v1/events/stream',
    fetch: doFetch = (...a) => globalThis.fetch(...a),
    setTimeout: later = (...a) => globalThis.setTimeout(...a),
    clearTimeout: cancel = (...a) => globalThis.clearTimeout(...a),
    random = Math.random,
    now = () => Date.now(),
    onStatus = () => {},
    onUnauthorized = () => {},
    debounce = 25,
  } = opts;

  /** @type {Set<{ topics: Set<string>, handler: (e: any) => void, seen: Map<string, number> }>} seen: event id -> time */
  const subs = new Set();
  let status = 'idle';
  let current = null; // { ctrl, topics: string }
  let pending = null; // a replacement stream waiting for its `ready`
  let attempt = 0;
  let retryTimer = null;
  let changeTimer = null;
  let needResync = false;
  let stopped = false; // revoked / 401: wait for a topic change

  const setStatus = (s) => {
    if (s === status) return;
    status = s;
    onStatus(s);
  };

  const wanted = () => [...new Set([...subs].flatMap((s) => [...s.topics]))].sort().join(',');

  function deliver(sub, ev) {
    if (ev.topic !== undefined) {
      if (!sub.topics.has(ev.topic)) return;
      if (ev.id) {
        const t = now();
        for (const [k, at] of sub.seen) if (t - at > DEDUPE_MS) sub.seen.delete(k);
        if (sub.seen.has(ev.id)) return;
        sub.seen.set(ev.id, t);
      }
    }
    try {
      sub.handler(ev);
    } catch (e) {
      console.error('live handler failed', e);
    }
  }
  const broadcast = (ev) => [...subs].forEach((s) => deliver(s, ev));

  function scheduleRetry(delay) {
    cancel(retryTimer);
    retryTimer = later(() => {
      retryTimer = null;
      open();
    }, delay);
  }

  function lost(conn, { soon = false } = {}) {
    if (conn !== current && conn !== pending) return;
    conn.ctrl.abort();
    if (conn === pending) pending = null;
    if (conn === current) current = null;
    if (stopped || !wanted()) return;
    needResync = true;
    // A replacement may still be on its way; otherwise retry.
    if (pending) return;
    setStatus('reconnecting');
    scheduleRetry(soon ? 250 + Math.round(random() * 1250) : backoffDelay(attempt++, { random }));
  }

  function onMessage(conn, { event, data }) {
    if (event === 'ready') {
      if (conn === pending) {
        current?.ctrl.abort();
        current = conn;
        pending = null;
      }
      attempt = 0;
      setStatus('live');
      if (needResync) {
        needResync = false;
        broadcast({ kind: 'resync' });
      }
      return;
    }
    if (conn !== current) return;
    if (event === 'resync') return broadcast({ kind: 'resync' });
    if (event === 'shutdown') return lost(conn, { soon: true });
    if (event === 'revoked') {
      stop(conn, 'revoked');
      return broadcast({ kind: 'revoked', data: safeJson(data) });
    }
    const ev = safeJson(data);
    if (ev && typeof ev.topic === 'string') broadcast({ id: ev.id ?? null, topic: ev.topic, kind: ev.kind ?? event, data: ev.data ?? null, receivedAt: now() });
  }

  function stop(conn, why) {
    conn.ctrl.abort();
    if (conn === current) current = null;
    if (conn === pending) pending = null;
    stopped = true;
    // Events are missed until a later stream starts: refetch then.
    needResync = true;
    setStatus(why);
  }

  async function open() {
    const topics = wanted();
    if (!topics) return closeAll();
    if (stopped) return;
    const conn = { ctrl: new AbortController(), topics };
    if (current && current.topics === topics) return;
    if (pending) pending.ctrl.abort();
    pending = conn;
    if (!current) setStatus(status === 'reconnecting' ? 'reconnecting' : 'connecting');
    let res;
    try {
      res = await doFetch(`${url}?topics=${encodeURIComponent(topics)}`, {
        credentials: 'same-origin',
        headers: { Accept: 'text/event-stream', 'X-Requested-With': 'oxidocket' },
        signal: conn.ctrl.signal,
      });
    } catch {
      return lost(conn);
    }
    if (conn !== pending && conn !== current) return;
    if (res.status === 401) {
      stop(conn, 'revoked');
      onUnauthorized();
      return;
    }
    // A topic was refused (deleted issue, lost access): retrying the same
    // topics can't help. Stop until consumers change what they follow.
    if ([403, 404, 422].includes(res.status)) {
      stop(conn, 'revoked');
      broadcast({ kind: 'revoked', data: { status: res.status } });
      return;
    }
    if (!res.ok || !res.body) return lost(conn);
    const feed = sseParser();
    const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
    try {
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        for (const msg of feed(value)) {
          onMessage(conn, msg);
          if (conn !== current && conn !== pending) return reader.cancel().catch(() => {});
        }
      }
    } catch {
      /* aborted or network error */
    }
    lost(conn);
  }

  function closeAll() {
    cancel(retryTimer);
    current?.ctrl.abort();
    pending?.ctrl.abort();
    current = pending = null;
    setStatus('idle');
  }

  function topicsChanged() {
    cancel(changeTimer);
    changeTimer = later(() => {
      changeTimer = null;
      stopped = false;
      if (status === 'revoked') setStatus('idle');
      if (retryTimer) return; // the pending retry will use the new topics
      open();
    }, debounce);
  }

  return {
    /**
     * Follow `topics`; returns an unsubscribe function.
     * @param {string[]} topics @param {(e: { topic?: string, kind: string, data?: any }) => void} handler
     */
    subscribe(topics, handler) {
      const sub = { topics: new Set(topics.filter(Boolean)), handler, seen: new Map() };
      subs.add(sub);
      topicsChanged();
      return () => {
        subs.delete(sub);
        topicsChanged();
      };
    },
    get status() {
      return status;
    },
    /** Start again after a stop (e.g. once the user has signed in again). */
    resume() {
      if (!stopped) return;
      stopped = false;
      setStatus('reconnecting');
      open();
    },
    /** For tests and sign-out. */
    close() {
      subs.clear();
      cancel(changeTimer);
      closeAll();
    },
  };
}

function safeJson(s) {
  try {
    return s ? JSON.parse(s) : null;
  } catch {
    return null;
  }
}
