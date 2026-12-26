// SPDX-License-Identifier: MPL-2.0

// Losing access while something is on the screen. A list hears only of what
// happens in its own project; that another one is closed to you shows in the
// lists of your projects and spaces, which the shell keeps fresh.
import { untrack } from 'svelte';
import { projects } from './projects.svelte.js';
import { session } from './session.svelte.js';
import { spaces } from './spaces.svelte.js';

/** Call `look` whenever you lost a project or space. Within an effect or a component. @param {() => void} look */
export function onAccessLost(look) {
  let before = [];
  $effect(() => {
    const now = new Set([...projects.items, ...spaces.items].map((x) => x.id));
    const lost = before.some((id) => !now.has(id));
    before = [...now];
    if (lost && untrack(() => session.user)) untrack(look);
  });
}
