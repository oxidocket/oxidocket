// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Where the focus is after you went to another screen.
import { flushSync, mount, tick, unmount } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import RouteView from './RouteView.svelte';
import Screen from './__fixtures__/Screen.svelte';
import { nav } from '../state/nav.svelte.js';

let app;
const go = async (path, params = {}, name = path, more = {}) => {
  Object.assign(nav, { route: { name, public: name === 'public', load: async () => ({ default: Screen }) }, path, params, query: {}, corrected: false, ...more });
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
it('is on the heading of the next page of the same kind, though the button that was pressed is still there', async () => {
  await go('/page/1', { heading: 'One', button: true }, 'page');
  const button = main().querySelector('button');
  button.focus();
  await go('/page/2', { heading: 'Two', button: true }, 'page');
  expect(main().querySelector('button')).toBe(button);
  expect(document.activeElement.textContent).toBe('Two');
});
it.each([
  ['only the query changed', '/a', 'a', {}],
  ['only the address was corrected', '/a-new', 'a', { corrected: true }],
  ['the screen is a public one', '/public', 'public', {}],
])('stays where it is when %s', async (_, path, name, more) => {
  await go('/a', { heading: 'A', button: true }, 'a');
  const search = document.body.appendChild(document.createElement('input'));
  search.focus();
  await go(path, { heading: 'A', button: true }, name, more);
  expect(document.activeElement).toBe(search);
});
it('stays in a field outside of the screen and in a dialog', async () => {
  const dialog = document.body.appendChild(document.createElement('dialog'));
  dialog.setAttribute('open', '');
  const field = dialog.appendChild(document.createElement('input'));
  field.focus();
  await go('/b', { heading: 'B' });
  expect(document.activeElement).toBe(field);
  dialog.remove();
});
it('leaves a search field beside the screen for the heading', async () => {
  main().querySelector('button').focus();
  const search = document.body.appendChild(document.createElement('input'));
  go('/b', { heading: 'B' });
  search.focus();
  for (let i = 0; i < 5; i++) await tick();
  expect(document.activeElement.textContent).toBe('B');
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
it('goes back without a connection to a screen that is loaded', async () => {
  const online = vi.spyOn(navigator, 'onLine', 'get').mockReturnValue(false);
  await go('/far', { heading: 'Far' }, 'far', { route: { name: 'far', load: () => Promise.reject(new TypeError('Failed to fetch')) } });
  await go('/b', { heading: 'B' });
  expect(main().querySelector('h1').textContent).toBe('B');
  expect(main().querySelector('[role=alert]')).toBeNull();
  online.mockRestore();
});
it('says that there is no connection, and shows the screen once there is', async () => {
  const online = vi.spyOn(navigator, 'onLine', 'get').mockReturnValue(false);
  const load = vi.fn().mockRejectedValueOnce(new TypeError('Failed to fetch')).mockResolvedValue({ default: Screen });
  await go('/far', { heading: 'Far' }, 'far', { route: { name: 'far', load } });
  expect(main().querySelector('[role=alert]').textContent).toContain('no connection');
  expect(main().querySelector('h1').textContent).toBe('A');
  online.mockRestore();
  dispatchEvent(new Event('online'));
  flushSync();
  await vi.waitFor(() => (flushSync(), expect(main().querySelector('h1').textContent).toBe('Far')));
  expect(main().querySelector('[role=alert]')).toBeNull();
});
it('announces the title, but not of a screen that is gone', async () => {
  vi.useFakeTimers();
  document.title = 'B';
  await go('/b', { heading: 'B' });
  vi.advanceTimersByTime(50);
  flushSync();
  expect(main().querySelector('[aria-live]').textContent).toBe('B');
  await go('/c', { heading: 'C' });
  await vi.advanceTimersByTimeAsync(0);
  unmount(app);
  // (As when a test file has ended.)
  vi.stubGlobal('document', undefined);
  expect(() => vi.runAllTimers()).not.toThrow();
  vi.unstubAllGlobals();
  vi.useRealTimers();
  app = mount(RouteView, { target: main() });
});
