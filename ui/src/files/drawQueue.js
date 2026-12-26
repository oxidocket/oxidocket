// SPDX-License-Identifier: MPL-2.0

/**
 * Pages are drawn a few at a time, the nearest to the reader first, so that the
 * one in view is never behind those that were passed on the way to it. Jobs of
 * the same `owner` follow each other: what one costs can be told from the next.
 * @param {() => number} [atOnce]
 */
export function createDrawQueue(atOnce = () => 1) {
  /** @type {Set<{ distance: () => number, owner: any, start: () => void }>} */
  const waiting = new Set();
  /** The owners of what is being drawn. */
  const busy = [];

  function next() {
    const ready = [...waiting].filter((job) => !busy.includes(job.owner));
    if (busy.length >= atOnce() || !ready.length) return;
    const job = ready.reduce((a, b) => (b.distance() < a.distance() ? b : a));
    waiting.delete(job);
    job.start();
    next();
  }

  /**
   * @template T
   * @param {() => number} distance from the reader, asked when it matters
   * @param {() => Promise<T>} draw
   * @param {AbortSignal} signal before its turn, the job is dropped; `draw` sees to the rest
   * @param {any} [owner]
   * @returns {Promise<T>}
   */
  return function enqueue(distance, draw, signal, owner = {}) {
    return new Promise((resolve, reject) => {
      const drop = () => {
        waiting.delete(job);
        reject(signal.reason);
      };
      const job = {
        distance,
        owner,
        start() {
          signal.removeEventListener('abort', drop);
          busy.push(owner);
          draw()
            .then(resolve, reject)
            .finally(() => {
              busy.splice(busy.indexOf(owner), 1);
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
