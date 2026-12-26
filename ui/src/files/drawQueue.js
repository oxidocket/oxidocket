// SPDX-License-Identifier: MPL-2.0

/**
 * Pages are drawn one at a time, the nearest to the reader first, so that the
 * one in view is never behind those that were passed on the way to it.
 */
export function createDrawQueue() {
  /** @type {Set<{ distance: () => number, start: () => void }>} */
  const waiting = new Set();
  let busy = false;

  function next() {
    if (busy || !waiting.size) return;
    const job = [...waiting].reduce((a, b) => (b.distance() < a.distance() ? b : a));
    waiting.delete(job);
    job.start();
  }

  /**
   * @template T
   * @param {() => number} distance from the reader, asked when it matters
   * @param {() => Promise<T>} draw
   * @param {AbortSignal} signal before its turn, the job is dropped; `draw` sees to the rest
   * @returns {Promise<T>}
   */
  return function enqueue(distance, draw, signal) {
    return new Promise((resolve, reject) => {
      const drop = () => {
        waiting.delete(job);
        reject(signal.reason);
      };
      const job = {
        distance,
        start() {
          signal.removeEventListener('abort', drop);
          busy = true;
          draw()
            .then(resolve, reject)
            .finally(() => {
              busy = false;
              next();
            });
        },
      };
      if (signal.aborted) return reject(signal.reason);
      signal.addEventListener('abort', drop, { once: true });
      waiting.add(job);
      // Let the pages that appear together all get in line first.
      queueMicrotask(next);
    });
  };
}
