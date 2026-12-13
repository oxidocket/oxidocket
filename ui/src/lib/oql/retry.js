// SPDX-License-Identifier: MPL-2.0

// Searches are rate limited per user (429 with Retry-After). Rather than
// showing an error, wait as asked and try again, quietly, a few times.

const MAX_WAIT_MS = 10_000;

const abortError = () => Object.assign(new Error('Aborted'), { name: 'AbortError' });
const defaultSleep = (ms, signal) =>
  new Promise((resolve, reject) => {
    const timer = setTimeout(resolve, ms);
    signal?.addEventListener('abort', () => (clearTimeout(timer), reject(abortError())), { once: true });
  });

/**
 * Run `fn`, retrying on 429.
 * @template T
 * @param {() => Promise<T>} fn
 * @param {{ attempts?: number, signal?: AbortSignal, onWait?: (ms: number) => void,
 *           sleep?: (ms: number, signal?: AbortSignal) => Promise<void>, random?: () => number }} [opts]
 * @returns {Promise<T>}
 */
export async function patiently(fn, { attempts = 4, signal, onWait, sleep = defaultSleep, random = Math.random } = {}) {
  for (let attempt = 1; ; attempt++) {
    try {
      return await fn();
    } catch (e) {
      if (e?.status !== 429 || attempt >= attempts) throw e;
      const asked = e.retryAfter != null ? e.retryAfter * 1000 : 500 * 2 ** (attempt - 1) * (0.5 + random() / 2);
      const ms = Math.min(MAX_WAIT_MS, Math.round(asked));
      onWait?.(ms);
      await sleep(ms, signal);
      if (signal?.aborted) throw abortError();
    }
  }
}
