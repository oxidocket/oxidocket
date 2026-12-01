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

const state = $state({ /** @type {Array<{ token: number, commands: any[] }>} */ groups: [] });
let seq = 0;

/** @param {import('./commands.js').Command[]} commands @returns {() => void} unregister */
export function registerCommands(commands) {
  const token = ++seq;
  // Called from components' effects: don't make them depend on the registry.
  untrack(() => {
    state.groups = [...state.groups, { token, commands }];
  });
  return () =>
    untrack(() => {
      state.groups = state.groups.filter((g) => g.token !== token);
    });
}

/** Registered commands; later registrations win on id clashes (the most specific screen). */
export function contextCommands() {
  const byId = new Map();
  for (const g of state.groups) for (const c of g.commands) byId.set(c.id, c);
  return [...byId.values()];
}
