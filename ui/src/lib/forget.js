// SPDX-License-Identifier: MPL-2.0

// What this tab learned as one person must not show to the next one who signs
// on in it. State that outlives the screens says here how it is emptied:
//
//   export const resetThings = onForget(() => { things.items = []; });
//
// and an answer that may come back after that checks whose it is:
//
//   const still = samePerson();
//   const items = await api.get('/things');
//   if (still()) things.items = items;
//
// forget.test.js fails for shared state that does neither.

const resets = new Set();
let person = 0;

/** @template {() => void} T @param {T} reset @returns {T} the same function */
export function onForget(reset) {
  resets.add(reset);
  return reset;
}

/** Someone signed out, or their session ended. */
export function forgetPerson() {
  person++;
  for (const reset of resets) reset();
}

/** Whether the person who was here when you asked still is. @returns {() => boolean} */
export function samePerson() {
  const mine = person;
  return () => mine === person;
}
