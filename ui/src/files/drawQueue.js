// SPDX-License-Identifier: MPL-2.0

/** What a drawing without the permit fails with when it turns out to be costly: it is drawn again later. */
export const COSTLY = new Error('This drawing needs the permit');

/** Milliseconds: how long one with the permit works while others wait for a turn, and one without it. */
export const [TURN, BRIEF] = [500, 3000];

/**
 * What draws a page. `hold` stops it where it is, and `go` lets it go on from
 * there, now with the permit. `done` ends it, also when it is held.
 * @template T
 * @typedef {{ done: Promise<T>, hold: () => Promise<void>, go: () => void }} Work
 */

/**
 * Pages are drawn a few at a time, the nearest to the reader first, so that the
 * one in view is never behind those that were passed on the way to it. Jobs of
 * the same `owner` follow each other: what one costs can be told from the next.
 *
 * Costly pages slow each other down, and the whole tab with them, much more
 * than twice. So only one at a time has the permit to be costly. Nobody knows
 * before which ones are, so another begins without it, and gives up its place
 * when it turns out to be one.
 *
 * The permit goes round: whoever has worked least gets it. So a page waits for
 * each other one about as long as it works itself, however long they need.
 * @param {() => number} [atOnce]
 */
export function createDrawQueue(atOnce = () => 1) {
  /** @typedef {{ distance: () => number, owner: any, costly: boolean, worked: number, work: Work<any>|null, begin: (permit: boolean) => void }} Job */
  /** @type {Set<Job>} Those that have not begun, and those that are held. */
  const waiting = new Set();
  /** @type {Set<Job>} */
  const busy = new Set();
  /** The jobs that have begun, by their owner. */
  const begun = new Map();
  /** Who may be costly now. */
  let permitted = null;

  /** Those that could work now, if `leaving` stopped. */
  const ready = (leaving) =>
    [...waiting].filter((job) => (begun.get(job.owner) ?? job) === job && !(job.costly && permitted && permitted !== leaving));

  function next() {
    const able = ready();
    if (busy.size >= atOnce() || !able.length) return;
    const job = able.reduce((a, b) => ((b.worked - a.worked || b.distance() - a.distance()) < 0 ? b : a));
    // One that waits for the permit gets it before one that may not need it.
    const permit = !permitted && (job.costly || ![...waiting].some((other) => other.costly));
    waiting.delete(job);
    busy.add(job);
    begun.set(job.owner, job);
    if (permit) permitted = job;
    job.begin(permit);
    next();
  }

  /**
   * @template T
   * @param {() => number} distance from the reader, asked when it matters
   * @param {(permit: boolean) => Work<T>} draw
   * @param {AbortSignal} signal before its turn, the job is dropped; `draw` sees to the rest
   * @param {any} [owner]
   * @returns {Promise<T>}
   */
  return function enqueue(distance, draw, signal, owner = {}) {
    return new Promise((resolve, reject) => {
      let timer;
      /** When it began or went on. */
      let since = 0;
      const count = () => {
        const now = performance.now();
        job.worked += now - since;
        since = now;
      };
      const drop = () => {
        waiting.delete(job);
        reject(signal.reason);
      };
      /** It does not work any more, for now or for good. */
      const leave = () => {
        clearInterval(timer);
        busy.delete(job);
        if (permitted === job) permitted = null;
      };
      const end = () => {
        leave();
        waiting.delete(job);
        begun.delete(owner);
        job.work = null;
      };
      /** Its turn is over. If someone else is next, it stops as soon as it can. */
      async function look() {
        count();
        const { work } = job;
        if (!ready(job).some((other) => other.worked <= job.worked)) return;
        clearInterval(timer);
        await work.hold();
        if (job.work !== work) return;
        // It may have taken long to stop.
        count();
        leave();
        job.costly = true;
        waiting.add(job);
        next();
      }
      const job = {
        distance,
        owner,
        costly: false,
        worked: 0,
        work: null,
        begin(permit) {
          since = performance.now();
          timer = setInterval(look, permit ? TURN : BRIEF);
          if (job.work) return job.work.go();
          signal.removeEventListener('abort', drop);
          job.work = draw(permit);
          job.work.done
            .finally(end)
            .then(resolve, (e) => {
              if (e !== COSTLY) return reject(e);
              job.costly = true;
              wait();
            })
            .finally(next);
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
