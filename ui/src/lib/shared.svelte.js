// SPDX-License-Identifier: MPL-2.0

/**
 * Make state that outlives the screen that asks for it first. That may happen
 * inside a `$derived`, and Svelte never wakes a `$derived` for state that was
 * made in it: whatever loads later would not show. In a root of its own the
 * state belongs to nobody.
 * @template T @param {() => T} make @returns {T}
 */
export function makeShared(make) {
  let made;
  $effect.root(() => {
    made = make();
  });
  // Where nothing is reactive (tests without a document) there are no roots.
  return made ?? make();
}
