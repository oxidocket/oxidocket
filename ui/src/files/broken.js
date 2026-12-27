// SPDX-License-Identifier: MPL-2.0

/**
 * Something that can break for good while others wait for its answers. Racing
 * each answer against one promise that says so would keep all of them for as
 * long as that is pending, in WebKit with what they brought: every page that was
 * ever read. So those that wait are entered here, and taken out again.
 */
export function createBroken() {
  /** @type {Set<(problem: Error) => void>} */
  const waiting = new Set();
  let problem = null;
  let tell;
  return {
    /** Settles once, with the problem. It lives long: for one listener, not for each answer. @type {Promise<Error>} */
    told: new Promise((resolve) => (tell = resolve)),
    /** How many wait. */
    get waiting() {
      return waiting.size;
    },
    /** It broke: only the first problem counts. */
    reject(reason) {
      if (problem) return;
      problem = reason;
      for (const stop of waiting) stop(reason);
      waiting.clear();
      tell(reason);
    },
    /** The outcome of `answer`, or the problem if it breaks before that. @template T @param {Promise<T>} answer @returns {Promise<T>} */
    or: (answer) =>
      new Promise((resolve, reject) => {
        if (problem) reject(problem);
        else waiting.add(reject);
        const over = (settle) => (value) => {
          waiting.delete(reject);
          settle(value);
        };
        answer.then(over(resolve), over(reject));
      }),
  };
}
