// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0
// Your unused files over all places: "none" is said only when that is known.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, expect, it, vi } from 'vitest';
import { api, ApiError } from '../../lib/api.js';
import { forgetPerson } from '../../lib/forget.js';
import { session } from '../../state/session.svelte.js';
import Files from './Files.svelte';

let app;
afterEach(async () => {
  await unmount(app);
  document.body.replaceChildren();
  forgetPerson();
  vi.restoreAllMocks();
});
async function show(unused) {
  session.user = { id: 'ada', username: 'ada' };
  vi.spyOn(api, 'list').mockImplementation(async (path) => (path.endsWith('/unused') ? unused() : path.startsWith('/projects') ? [{ id: 'p', key: 'OXI', name: 'Oxi' }] : []));
  app = mount(Files, { target: document.body });
  await new Promise((done) => setTimeout(done, 30));
  flushSync();
  return document.querySelector('[role=status]').textContent;
}
it('says that there are none', async () => expect(await show(() => [])).toBe('You have no unused files.'));
it('does not say so when a list did not load, and stops looking', async () => {
  const fail = () => {
    throw new ApiError(500, { detail: 'No luck.' });
  };
  expect(await show(fail)).toBe('');
  expect(document.querySelector('[role=alert]').textContent).toContain('Oxi: No luck.');
});
