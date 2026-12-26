// SPDX-License-Identifier: MPL-2.0

// Photos come from strangers, too, and one could be made to keep the check
// busy. So it runs in a worker: the page goes on, and the time is limited.

/** More than any photo of 25 MB needs, also on an old phone. */
export const LIMIT = 20_000;

let last = Promise.resolve();
/**
 * `withoutPlace` (place.js) for a file. One at a time: the time is for this
 * photo, not for those before it.
 * @param {() => Promise<Uint8Array>} read called when it is its turn
 * @param {string} kind
 * @param {AbortSignal} [signal]
 * @returns {ReturnType<typeof import('./place.js').withoutPlace>}
 */
export function checkedPlace(read, kind, signal) {
  const answer = last.then(async () => {
    signal?.throwIfAborted();
    const bytes = await read();
    signal?.throwIfAborted();
    // Only in tests.
    if (typeof Worker === 'undefined') return (await import('./place.js')).withoutPlace(bytes, kind);
    return inWorker(bytes, kind, signal);
  });
  last = answer.catch(() => {});
  return answer;
}

function inWorker(bytes, kind, signal) {
  const worker = new Worker(new URL('./placeWorker.js', import.meta.url), { type: 'module' });
  let timer;
  let cancel;
  return new Promise((done, stop) => {
    const unsure = () => done({ place: 'unsure' });
    timer = setTimeout(unsure, LIMIT);
    cancel = () => stop(signal.reason);
    signal?.addEventListener('abort', cancel);
    worker.onmessage = ({ data }) => done(data);
    // It could not start, or it ran out of memory.
    worker.onerror = unsure;
    worker.onmessageerror = unsure;
    worker.postMessage({ bytes, kind }, [bytes.buffer]);
  }).finally(() => {
    clearTimeout(timer);
    signal?.removeEventListener('abort', cancel);
    worker.terminate();
  });
}
