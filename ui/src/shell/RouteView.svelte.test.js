// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Where the focus is after you went to another screen.
import { flushSync, mount, tick, unmount } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import RouteView from './RouteView.svelte';
import Screen from './__fixtures__/Screen.svelte';
import { nav } from '../state/nav.svelte.js';

let app;
const go = async (path, params = {}) => {
  Object.assign(nav, { route: { name: path, load: async () => ({ default: Screen }) }, path, params, query: {}, corrected: false });
  flushSync();
  for (let i = 0; i < 5; i++) await tick();
};
const main = () => document.getElementById('main');
beforeEach(async () => {
  document.body.innerHTML = '<main id="main" tabindex="-1"></main>';
  app = mount(RouteView, { target: main() });
  await go('/a', { heading: 'A', button: true });
});
afterEach(() => unmount(app));

it('is on the heading', async () => {
  main().querySelector('button').focus();
  await go('/b', { heading: 'B' });
  expect(document.activeElement).toBe(main().querySelector('h1'));
  expect(document.activeElement.textContent).toBe('B');
});
it('stays in the field that the new screen has ready', async () => {
  main().querySelector('button').focus();
  await go('/new', { heading: 'New', field: true });
  expect(document.activeElement).toBe(main().querySelector('textarea'));
});
it('is on the heading as soon as there is one', async () => {
  const params = $state({ heading: '' });
  await go('/slow', params);
  expect(document.activeElement).toBe(main());
  params.heading = 'Here now';
  flushSync();
  await vi.waitFor(() => expect(document.activeElement).toBe(main().querySelector('h1')));
});
it('stays where someone went while the heading was on its way', async () => {
  const params = $state({ heading: '', button: true });
  await go('/slow', params);
  main().querySelector('button').focus();
  params.heading = 'Here now';
  flushSync();
  await new Promise((done) => setTimeout(done, 20));
  expect(document.activeElement).toBe(main().querySelector('button'));
});
