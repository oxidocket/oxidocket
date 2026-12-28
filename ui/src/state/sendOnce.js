// SPDX-License-Identifier: MPL-2.0

// Send something new (a comment, a page) again after its answer got lost,
// without having it twice: what was sent is noted, over a reload too, and the
// next time we look first whether it arrived.
import { ApiError } from '../lib/api.js';
import { serverNow } from '../lib/clock.js';
import { clearSent, loadSent, noteSent } from '../lib/drafts.js';

/** Longer, and nobody knows any more (ms). */
const PATIENCE = 30_000;
/** Not when nothing answered, or only something in between: then it may have arrived. */
const isAnswer = (e) => e instanceof ApiError && (e.blocked || ![0, 502, 504].includes(e.status));

/**
 * `at` and `field`: where the note is kept (lib/drafts.js). After a rejection,
 * `loadSent(at, field)` says whether it may have arrived all the same.
 * @template T
 * @param {string} at @param {string} field @param {string} text all of what is sent
 * @param {{ send: (options: { signal: AbortSignal }) => Promise<T>,
 *           find: (sent: { text: string, since: number }, patiently: () => { signal: AbortSignal }) => Promise<T | null | undefined> }} how
 *   `find`: what it became, made since `since` (the time of the server)
 * @returns {Promise<T>}
 */
export async function sendOnce(at, field, text, { send, find }) {
  const patiently = () => ({ signal: AbortSignal.timeout(PATIENCE) });
  const sentBefore = loadSent(at, field);
  const before = sentBefore?.text === text ? sentBefore : null;
  if (before) {
    const made = await find(before, patiently);
    if (made) {
      clearSent(at, field);
      return made;
    }
  }
  // The clock of the server, give or take a little.
  const note = before ?? { text, since: serverNow() - 5000 };
  noteSent(at, field, note);
  // Another one may be on its way by the time this one is answered.
  const settled = () => loadSent(at, field)?.since === note.since && clearSent(at, field);
  try {
    const made = await send(patiently());
    settled();
    return made;
  } catch (e) {
    if (isAnswer(e)) settled();
    throw e;
  }
}
