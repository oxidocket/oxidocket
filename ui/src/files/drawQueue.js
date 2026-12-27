// SPDX-License-Identifier: MPL-2.0

/** What a drawing without the permit fails with when it turns out to be costly: it is drawn again later. */
export const COSTLY = new Error('This drawing needs the permit');
/** The same for one that needs more memory than each page has. */
export const LARGE = new Error('This drawing needs much memory');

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
 * The permit goes round: the owner that has worked least gets it. So a page waits
 * for each other owner about as long as it works itself, however many pages they
 * have and however long those need. An owner is known while it has pages here. A
 * new one starts level with the least that the others have worked: it does not
 * push ahead of them, nor wait until they have done as much as it did before.
 *
 * Only one at a time is large, and keeps its memory until it is done, also while
 * it is held.
 * @param {() => number} [atOnce]
 */
export function createDrawQueue(atOnce = () => 1) {
  /** @typedef {{ distance: () => number, owner: Owner, costly: boolean, large: boolean, work: Work<any>|null, count: () => void, begin: (permit: boolean) => void }} Job */
  /** `worked`: milliseconds. `begun`: the job of it that has begun. @typedef {{ jobs: number, worked: number, begun: Job|null }} Owner */
  /** @type {Set<Job>} Those that have not begun, and those that are held. */
  const waiting = new Set();
  /** @type {Set<Job>} */
  const busy = new Set();
  /** @type {Map<any, Owner>} Those that have jobs here. */
  const owners = new Map();
  /** Who may be costly now. */
  let permitted = null;
  /** Who has much memory. */
  let largest = null;

  /** Those that could work now, if `leaving` stopped. */
  const ready = (leaving) =>
    [...waiting].filter((job) => (job.owner.begun ?? job) === job && !(job.costly && permitted && permitted !== leaving) && !(job.large && largest && largest !== job));

  function ownerOf(key) {
    let owner = owners.get(key);
    if (!owner) {
      for (const job of busy) job.count();
      const worked = owners.size ? Math.min(...[...owners.values()].map((other) => other.worked)) : 0;
      owners.set(key, (owner = { jobs: 0, worked, begun: null }));
    }
    owner.jobs++;
    return owner;
  }

  function next() {
    const able = ready();
    if (busy.size >= atOnce() || !able.length) return;
    const job = able.reduce((a, b) => ((b.owner.worked - a.owner.worked || b.distance() - a.distance()) < 0 ? b : a));
    // One that waits for the permit gets it before one that may not need it.
    const permit = !permitted && (job.costly || ![...waiting].some((other) => other.costly));
    waiting.delete(job);
    busy.add(job);
    job.owner.begun = job;
    if (permit) permitted = job;
    if (job.large) largest = job;
    job.begin(permit);
    next();
  }

  /**
   * @template T
   * @param {() => number} distance from the reader, asked when it matters
   * @param {(permit: boolean, large: boolean, claim: () => boolean) => Work<T>} draw `claim`: it turns out to be large. True: it can go on
   * @param {AbortSignal} signal before its turn, the job is dropped; `draw` sees to the rest
   * @param {any} [key] the owner
   * @returns {Promise<T>}
   */
  return function enqueue(distance, draw, signal, key = {}) {
    const owner = ownerOf(key);
    return new Promise((resolve, reject) => {
      let timer;
      /** When it began or went on. */
      let since = 0;
      const claim = () => {
        largest ??= job;
        return largest === job;
      };
      const drop = () => {
        waiting.delete(job);
        reject(signal.reason);
      };
      /** It does not work any more, for now or for good. */
      const leave = () => {
        clearInterval(timer);
        // It may have taken long to stop.
        if (busy.delete(job)) job.count();
        if (permitted === job) permitted = null;
      };
      const end = () => {
        leave();
        waiting.delete(job);
        if (largest === job) largest = null;
        owner.begun = null;
        job.work = null;
      };
      /** Its turn is over. If someone else is next, it stops as soon as it can. */
      async function look() {
        job.count();
        const { work } = job;
        if (!ready(job).some((other) => other.owner.worked <= owner.worked)) return;
        clearInterval(timer);
        await work.hold();
        if (job.work !== work) return;
        leave();
        job.costly = true;
        waiting.add(job);
        next();
      }
      const job = {
        distance,
        owner,
        costly: false,
        large: false,
        work: null,
        count() {
          const now = performance.now();
          owner.worked += now - since;
          since = now;
        },
        begin(permit) {
          since = performance.now();
          timer = setInterval(look, permit ? TURN : BRIEF);
          if (job.work) return job.work.go();
          signal.removeEventListener('abort', drop);
          job.work = draw(permit, job.large, claim);
          job.work.done
            .finally(end)
            .then(resolve, (e) => {
              if (e === COSTLY) job.costly = true;
              else if (e === LARGE) job.large = true;
              else return reject(e);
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
    }).finally(() => --owner.jobs || owners.delete(key));
  };
}
