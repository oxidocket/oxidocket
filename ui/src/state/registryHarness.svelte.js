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
