// SPDX-License-Identifier: MPL-2.0

/** What a drawing without the permit fails with when it turns out to be costly: it is drawn again later. */
export const COSTLY = new Error('This drawing needs the permit');

/**
 * Pages are drawn a few at a time, the nearest to the reader first, so that the
 * one in view is never behind those that were passed on the way to it. Jobs of
 * the same `owner` follow each other: what one costs can be told from the next.
 *
 * Costly pages slow each other down, and the whole tab with them, much more
 * than twice. So only one at a time has the permit to be costly. Nobody knows
 * before which ones are, so another begins without it, and gives up its place
 * when it turns out to be one.
 * @param {() => number} [atOnce]
 */
export function createDrawQueue(atOnce = () => 1) {
  /** @type {Set<{ distance: () => number, owner: any, costly: boolean, start: () => void }>} */
  const waiting = new Set();
  /** The owners of what is being drawn. */
  const busy = [];
  /** Who may be costly now. */
  let permitted = null;

  function next() {
    const ready = [...waiting].filter((job) => !busy.includes(job.owner) && !(job.costly && permitted));
    if (busy.length >= atOnce() || !ready.length) return;
    const job = ready.reduce((a, b) => (b.distance() < a.distance() ? b : a));
    waiting.delete(job);
    job.start();
    next();
  }

  /**
   * @template T
   * @param {() => number} distance from the reader, asked when it matters
   * @param {(permit: boolean, crowded: () => boolean) => Promise<T>} draw `crowded`: others wait for a place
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
        costly: false,
        start() {
          signal.removeEventListener('abort', drop);
          busy.push(owner);
          // One that waits for the permit gets it before one that may not need it.
          const permit = !permitted && (job.costly || ![...waiting].some((other) => other.costly));
          if (permit) permitted = job;
          draw(permit, () => waiting.size > 0)
            .then(resolve, (e) => {
              if (e !== COSTLY) return reject(e);
              job.costly = true;
              wait();
            })
            .finally(() => {
              if (permit) permitted = null;
              busy.splice(busy.indexOf(owner), 1);
              next();
            });
        },
      };
      const wait = () => {
        if (signal.aborted) return reject(signal.reason);
        signal.addEventListener('abort', drop, { once: true });
        waiting.add(job);
      };
      wait();
      // Let the pages that appear together all get in line first.
      queueMicrotask(next);
    });
  };
}
