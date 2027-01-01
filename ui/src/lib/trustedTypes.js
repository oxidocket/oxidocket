// SPDX-License-Identifier: MPL-2.0

// The CSP lets only named policies turn a string into HTML or into the address
// of a script (docs/ARCHITECTURE.md, "Trusted Types").

/**
 * A policy of ours, which the server has to allow by name (`CSP` in app.rs).
 * Its rules must make what they return, or keep it to themselves: never export
 * one that passes on any string. Without Trusted Types, its rules alone.
 * @param {`oxidocket-${string}`} name
 * @param {{ createHTML?: (value: string, ...rest: any[]) => string, createScriptURL?: (value: string) => string }} rules
 */
export const createPolicy = (name, rules) => globalThis.trustedTypes?.createPolicy(name, rules) ?? rules;

/**
 * For `{@html}` with what a policy makes again and again: gives the value from
 * before as long as the HTML is the same. Each time it is another object, and
 * Svelte would build the nodes again, which loses the focus and the selection.
 * @returns {<T>(html: T) => T}
 */
export function keepSame() {
  let kept;
  return (html) => (kept !== undefined && String(kept) === String(html) ? kept : (kept = html));
}
