// SPDX-License-Identifier: MPL-2.0

// Context commands: screens register the actions that make sense while they
// are showing (the issue list's j/k, the open issue's "change status"), and
// remove them when they go away. The palette, the keymap and the `?` overlay
// read them alongside the base commands (see commands.js).
//
// Usage inside a component:
//   $effect(() => registerCommands([{ id, title, group, keys, run }]));
// `bind: false` documents a key the screen handles itself (it is listed in
// the help overlay but not bound globally).

import { untrack } from 'svelte';

// The registrations live in a plain array, changed in place; a reactive
// counter tells readers (palette, `?` overlay, keymap) to look again.
// Rebuilding a reactive array from its current value lost registrations:
// screens register from effects, and an effect re-running in the same
// flush (the board route) could read a stale copy and write it back
// without the board's own commands.
/** @type {Array<{ token: number, commands: any[] }>} */
const groups = [];
const changes = $state({ n: 0 });
let seq = 0;

const changed = () => untrack(() => changes.n++);

/** @param {import('./commands.js').Command[]} commands @returns {() => void} unregister */
export function registerCommands(commands) {
  const token = ++seq;
  groups.push({ token, commands });
  // Called from components' effects: don't make them depend on the registry.
  changed();
  return () => {
    const i = groups.findIndex((g) => g.token === token);
    if (i < 0) return;
    groups.splice(i, 1);
    changed();
  };
}

/** Registered commands; later registrations win on id clashes (the most specific screen). */
export function contextCommands() {
  void changes.n; // re-read when screens register or leave
  const byId = new Map();
  for (const g of groups) for (const c of g.commands) byId.set(c.id, c);
  return [...byId.values()];
}
