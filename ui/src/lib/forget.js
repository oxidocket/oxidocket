// SPDX-License-Identifier: MPL-2.0

// What this tab learned as one person must not show to the next one who signs
// on in it. State that outlives the screens says here how it is emptied:
//
//   export const resetThings = onForget(() => { things.items = []; });
//
// That includes any note that a request is on its way (`inflight = null`): the
// API client drops the answers to someone who has left, so its promise never
// settles (`sender` in lib/api.js).
//
// forget.test.js fails for shared state that does not say how.

const resets = new Set();

/** @template {() => void} T @param {T} reset @returns {T} the same function */
export function onForget(reset) {
  resets.add(reset);
  return reset;
}

/** Someone signed out, or their session ended. */
export function forgetPerson() {
  for (const reset of resets) reset();
}
