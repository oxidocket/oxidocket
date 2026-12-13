// SPDX-License-Identifier: MPL-2.0

// Test harness for registry.test.js (compiled with runes): a "route" screen
// whose commands depend on its tab, and a "board" screen inside it.
import { registerCommands } from './registry.svelte.js';

export function mountScreens() {
  const route = $state({ tab: 'board' });
  const stop = $effect.root(() => {
    $effect(() => registerCommands([{ id: `route-${route.tab}`, title: 'Route', group: 'Board' }]));
    $effect(() => registerCommands([{ id: 'board-density', title: 'Density', group: 'Board' }]));
  });
  return { route, stop };
}

/** Two screens that both re-register in the same flush (the validator's case). */
export function mountTwo(register) {
  const s = $state({ n: 0 });
  const stop = $effect.root(() => {
    $effect(() => register([{ id: `route-${s.n}`, title: 'Route', group: 'Board' }]));
    $effect(() => register([{ id: `board-${s.n}`, title: 'Board', group: 'Board' }]));
  });
  return { s, stop };
}
