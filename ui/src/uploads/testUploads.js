// SPDX-License-Identifier: MPL-2.0

// Uploads that a test answers by hand, and a way to wait for them that does not
// depend on how fast the machine is.
import { vi } from 'vitest';
import { api, ApiError } from '../lib/api.js';
import { reading } from './testFiles.js';
import { Upload } from './uploads.svelte.js';

export const uploadId = (n) => `0197f0a2-0000-4abc-8def-${String(n).padStart(12, '0')}`;

/** Before each test: `sent` is what was sent, to be answered with `done` and `refuse`. */
export function uploadsByHand() {
  const sent = [];
  /** The uploads that go on, once for each start. A canceled one is here until it has noticed. */
  const started = [];
  const { start } = Upload.prototype;
  vi.spyOn(Upload.prototype, 'start').mockImplementation(function () {
    started.push(this);
    return start.call(this).finally(() => started.splice(started.indexOf(this), 1));
  });
  vi.spyOn(api, 'upload').mockImplementation(
    (path, file, options) =>
      new Promise((resolve, reject) => {
        const answer = (give) => (...what) => {
          one.open = false;
          give(...what);
        };
        const own = uploadId(sent.length + 1);
        const one = {
          path,
          file,
          ...options,
          open: true,
          done: answer((id = own, more) => resolve({ id, inline: true, ...more })),
          refuse: answer((status, problem, headers) => reject(new ApiError(status, problem, headers))),
        };
        options.signal.addEventListener('abort', answer(() => reject(new DOMException('x', 'AbortError'))));
        sent.push(one);
      }),
  );
  const waitsForTurn = (u) => u.state === 'waiting' && !u.isChecking && u.place !== null;
  function isSettled() {
    const open = sent.filter((s) => s.open).length;
    const others = started.length - open;
    return !reading.files && (!others || (open === 3 && started.filter(waitsForTurn).length === others));
  }
  /** Until nothing goes on by itself any more: what has not ended waits for an answer of the test, or for its turn. */
  async function settled() {
    // What is ready to go on does so first.
    do await new Promise((done) => setTimeout(done));
    while (!isSettled());
  }
  return { sent, settled };
}
