// SPDX-License-Identifier: MPL-2.0

// What is on the screen should follow the server. When asking again fails,
// go on trying, and say so when it keeps failing: an old text that looks
// current is worse than a notice.
import { isRetryable } from './connection.js';
import { backoffDelay } from './live.js';

/** Failures in a row before anyone is told. */
const QUIET = 2;

/**
 * @param {() => void} run ask again
 * @param {(on: boolean) => void} trouble whether what is shown may be out of date
 */
export function createRetry(run, trouble) {
  let failures = 0;
  let timer = null;
  const stop = () => {
    clearTimeout(timer);
    timer = null;
  };
  return {
    failed(e) {
      stop();
      // The session ended: signing on again refreshes everything.
      if (e?.status === 401) return;
      failures++;
      const again = isRetryable(e);
      if (failures > QUIET || !again) trouble(true);
      if (again) timer = setTimeout(run, backoffDelay(failures - 1));
    },
    worked() {
      stop();
      if (failures) trouble(false);
      failures = 0;
    },
    stop,
  };
}
