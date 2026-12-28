// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { expect, it } from 'vitest';
import { flushSync } from 'svelte';
import { makeShared } from './shared.svelte.js';

class Thing {
  name = $state('');
}
it('wakes the $derived that happened to ask for it first', () => {
  let thing;
  const seen = [];
  const stop = $effect.root(() => {
    const name = $derived((thing ??= makeShared(() => new Thing())).name);
    $effect(() => void seen.push(name));
  });
  flushSync();
  thing.name = 'loaded';
  flushSync();
  expect(seen).toEqual(['', 'loaded']);
  stop();
});
