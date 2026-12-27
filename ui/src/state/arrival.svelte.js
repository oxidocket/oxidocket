// SPDX-License-Identifier: MPL-2.0

// Whoever follows a link to a place on a screen (`#part-3`, `#comment-…`)
// gets there: each time, also when the address stays the same, and once, not
// again when the screen gets new content. The router says when (`nav.arrival`).
import { nav } from './nav.svelte.js';

/**
 * Call `go` for each arrival at the screen that this component shows.
 * `returning`: by Back, to where one was reading. The router scrolls there,
 * so show what the place needs, but do not move the view.
 * `go` returns false while the place is not there yet, and is asked again when
 * what it read has changed; or a function that ends what still moves the view,
 * which is called at the next arrival and when the component goes.
 * @param {(hash: string, returning: boolean) => boolean | void | (() => void)} go
 */
export function onArrival(go) {
  let done = null;
  /** @type {any} */ let stop;
  $effect(() => {
    const { arrival } = nav;
    if (!arrival || arrival === done) return;
    stop?.();
    stop = null;
    const answer = go(arrival.hash, arrival.returning);
    if (answer === false) return;
    done = arrival;
    stop = answer;
  });
  $effect(() => () => stop?.());
}

/**
 * For a screen whose parts have an `id`: bring the one that the address names
 * into view, and move the focus to its heading if that takes it.
 * @param {() => boolean} [ready] whether the parts are on the screen
 */
export function showParts(ready = () => true) {
  onArrival((hash, returning) => {
    if (!hash || returning) return;
    if (!ready()) return false;
    // After the shell has moved the focus to the title of a new screen.
    const timer = setTimeout(() => {
      const part = document.getElementById(hash.slice(1));
      part?.scrollIntoView({ block: 'start' });
      part?.querySelector('h2')?.focus({ preventScroll: true });
    }, 60);
    return () => clearTimeout(timer);
  });
}
