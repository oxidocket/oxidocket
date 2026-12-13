// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// (jsdom: the browser build of Svelte, where effects run.)
import { flushSync } from 'svelte';
import { describe, expect, it } from 'vitest';
import { contextCommands, registerCommands } from './registry.svelte.js';
import { mountScreens, mountTwo } from './registryHarness.svelte.js';

const ids = () => contextCommands().map((c) => c.id);

describe('command registry', () => {
  it('keeps every screen registered when another re-registers in the same flush', () => {
    // The board route registers its commands, the board inside it registers
    // its own, then the route re-registers (its inputs changed): the board's
    // commands must survive (they were lost, so `?` and the palette missed
    // the board keys).
    const { route, stop } = mountScreens();
    flushSync();
    expect(ids().sort()).toEqual(['board-density', 'route-board']);
    route.tab = 'reports';
    flushSync();
    expect(ids().sort()).toEqual(['board-density', 'route-reports']);
    stop();
    flushSync();
    expect(ids()).toEqual([]);
  });

  it('keeps both screens current when both re-register in the same flush', () => {
    const { s, stop } = mountTwo(registerCommands);
    flushSync();
    expect(ids().sort()).toEqual(['board-0', 'route-0']);
    s.n = 1;
    flushSync();
    expect(ids().sort()).toEqual(['board-1', 'route-1']);
    stop();
    flushSync();
    expect(ids()).toEqual([]);
  });

  it('unregisters only what it registered', () => {
    const a = registerCommands([{ id: 'a', title: 'A', group: 'X' }]);
    const b = registerCommands([{ id: 'b', title: 'B', group: 'X' }]);
    a();
    expect(ids()).toEqual(['b']);
    a();
    expect(ids()).toEqual(['b']);
    b();
    expect(ids()).toEqual([]);
  });
});
