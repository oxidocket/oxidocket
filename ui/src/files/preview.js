// SPDX-License-Identifier: MPL-2.0

// The preview of a file: whether there is a PDF to show, made by the server
// from an office document if need be. This is the only module that knows
// `GET|POST /attachments/{id}/preview`.
import { api } from '../lib/api.js';
import { isRetryable } from '../lib/connection.js';
import { backoffDelay } from '../lib/live.js';
import { live, liveState } from '../state/live.svelte.js';

/**
 * What the screen shows.
 *   `none`: the card, and nothing to say
 *   `busy`: the card and `note`: a preview is on its way
 *   `ready`: the document at `url`; `cut`: it is only the beginning of the file,
 *     `incomplete`: it lacks something that the file shows
 *   `failed`: the card and `note`; `again`: asking again may help
 *   `gone`: the file is deleted, or not ours to read any more
 * @typedef {{ kind: 'none'|'busy'|'ready'|'failed'|'gone', note?: string, url?: string, cut?: boolean, incomplete?: boolean, again?: boolean }} Shown
 */

const FAILED = {
  unreadable: 'No preview: the file is damaged, protected by a password, or not what its name says.',
  timeout: 'No preview: this document takes too long to convert.',
  out_of_memory: 'No preview: this document needs too much memory to convert.',
  result_too_large: 'No preview: this document is too large as a PDF.',
  unavailable: 'The preview is not available at the moment. We will try again.',
};

/** Up to this long, a reader may still be there when it is tried again. */
const SOON = 10 * 60_000;
/** Milliseconds until the server may be asked again. */
const untilThen = (retryAt) => Date.parse(retryAt ?? '') - Date.now() || 0;

/** @returns {Shown} */
export function shownFor({ state, reason, content_url: url, truncated, incomplete, retry_at: retryAt }) {
  switch (state) {
    case 'ready':
      // A server that does not say it yet: only a PDF is surely complete.
      return { kind: 'ready', url, cut: !!truncated, incomplete: incomplete ?? !/\/attachments\/[^/]+\/content$/.test(url) };
    case 'available':
    case 'waiting':
      return { kind: 'busy', note: 'Waiting for the preview…' };
    case 'converting':
      return { kind: 'busy', note: 'Preparing the preview…' };
    case 'too_large':
      return { kind: 'failed', note: 'This file is too large for a preview.' };
    case 'failed':
      // It can be a day. Nobody waits for that in front of the screen.
      if (reason === 'unavailable' && untilThen(retryAt) > SOON) return { kind: 'failed', note: 'There is no preview at the moment. Download the file to see it.' };
      return { kind: 'failed', note: Object.hasOwn(FAILED, reason) ? FAILED[reason] : FAILED.unreadable };
    default:
      return { kind: 'none' };
  }
}

const POLL = 5000;
/** With a live stream, asking is only for what it may have missed. */
const POLL_LIVE = 30_000;
/** The stream does not tell what happened before it had the topic. */
const POLL_FIRST = 2000;
/** `setTimeout` runs at once if it is to wait longer than this. */
const LONGEST = 2 ** 31 - 1;

/**
 * Follow the preview of an attachment while it is in view: ask for it if
 * nobody has yet, and tell `onchange` whenever there is something new to show.
 * @param {string} id
 * @param {(shown: Shown) => void} onchange
 * @param {string} [path] where to ask
 * @returns {() => void} stop
 */
export function followPreview(id, onchange, path = `/attachments/${id}/preview`) {
  let stopped = false;
  let timer = null;
  let unfollow = null;
  /** The stream has refused this file for good. */
  let refusedByStream = false;
  let failures = 0;
  /** After it was asked and still says no. Longer each time: our clock may be wrong. */
  let pause = POLL_LIVE;
  // Answers can overtake each other: only the last question counts.
  let asked = 0;

  const later = (ms, what) => {
    clearTimeout(timer);
    timer = setTimeout(what, Math.min(ms, LONGEST));
  };
  const look = () => ask('get');
  const listen = (on) => {
    if (on && !refusedByStream) unfollow ??= live.subscribe([`attachment:${id}`], heard);
    else {
      unfollow?.();
      unfollow = null;
    }
  };
  function heard({ kind, data }) {
    // Final for this file, or for another topic: the stream of the whole tab stops, and starts again without ours.
    if (kind === 'revoked') {
      refusedByStream = true;
      listen(false);
    }
    if (kind === 'attachment.preview' && data?.state === 'converting') onchange(shownFor(data));
    else look();
  }

  async function ask(method) {
    const mine = ++asked;
    clearTimeout(timer);
    let answer;
    try {
      answer = await api[method](path);
    } catch (e) {
      if (!stopped && mine === asked) refused(e);
      return;
    }
    if (stopped || mine !== asked) return;
    failures = 0;
    const { state, reason, retry_at: retryAt } = answer;
    const busy = state === 'waiting' || state === 'converting';
    const first = busy && !unfollow && !refusedByStream;
    listen(busy);
    onchange(shownFor(answer));
    if (busy) later(first ? POLL_FIRST : unfollow && liveState.status === 'live' ? POLL_LIVE : POLL, look);
    // Once: if the server still says so after we asked, there is no use in asking on.
    else if (state === 'available') method === 'get' ? ask('post') : later(POLL, look);
    else if (state === 'failed' && reason === 'unavailable') {
      later(Math.max(untilThen(retryAt), method === 'post' ? pause : 1000), () => ask('post'));
      if (method === 'post') pause *= 2;
    }
  }

  function refused(e) {
    listen(false);
    if (e.status === 404) return onchange({ kind: 'gone' });
    if (e.status === 401) return onchange({ kind: 'failed', note: 'Sign on again to see the preview.', again: true });
    if (e.status !== 408 && !isRetryable(e) && !e.maintenance) return onchange({ kind: 'none' });
    onchange({ kind: 'failed', note: e.status === 0 ? 'The preview could not be loaded. Check your connection.' : 'The preview is not available at the moment. We will try again.', again: true });
    later(e.maintenance ? 2 * POLL_LIVE : backoffDelay(++failures, { max: 60_000 }), look);
  }

  look();
  return () => {
    stopped = true;
    clearTimeout(timer);
    listen(false);
  };
}
