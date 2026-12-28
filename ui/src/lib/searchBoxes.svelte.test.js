// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// A search box writes to the address after a pause. Someone who has gone on in
// that pause is not thrown back.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

vi.mock('./api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(async () => ({ items: [], next_cursor: null })), list: vi.fn(async () => []) } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));
vi.mock('../state/nav.svelte.js', async (original) => ({ ...(await original()), navigate: vi.fn() }));

const { navigate } = await import('../state/nav.svelte.js');
const { emptyFilters } = await import('./issueFilters.js');
const { default: Users } = await import('../routes/admin/Users.svelte');
const { default: Spaces } = await import('../routes/admin/Spaces.svelte');
const { default: FilterBar } = await import('../issues/list/FilterBar.svelte');
const { default: BasicBuilder } = await import('../search/BasicBuilder.svelte');

const basic = { project: [], type: [], status: [], priority: [], assignee: [], label: [], text: '', order: '' };
const meta = (key) => ({ key, statuses: [], types: [], assignable: [], labels: [], sprints: [] });
const BOXES = {
  'the users': [Users, () => ({ query: {}, features: { identities: false } })],
  'the spaces': [Spaces, () => ({ query: {} })],
  'the issues of a project': [FilterBar, () => ({ filters: emptyFilters(), meta: meta('ONE'), onchange: navigate })],
  'the basic search': [BasicBuilder, () => ({ value: basic, onchange: navigate })],
};

let screen;
beforeEach(() => vi.useFakeTimers());
afterEach(async () => {
  vi.useRealTimers();
  if (screen) await unmount(screen);
  screen = null;
  document.body.replaceChildren();
  vi.clearAllMocks();
});
function type(what, props = BOXES[what][1]()) {
  screen = mount(BOXES[what][0], { target: document.body, props });
  flushSync();
  const box = document.querySelector('input[type=search]');
  box.value = 'head';
  box.dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
  navigate.mockClear();
}

it.each(Object.keys(BOXES))('%s: searches after a pause, unless the screen is gone', async (what) => {
  type(what);
  vi.advanceTimersByTime(1000);
  expect(navigate).toHaveBeenCalledOnce();
  await unmount(screen);
  document.body.replaceChildren();

  type(what);
  await unmount(screen);
  screen = null;
  vi.advanceTimersByTime(1000);
  expect(navigate).not.toHaveBeenCalled();
});

it('does not take the words along to another project', () => {
  const props = $state(BOXES['the issues of a project'][1]());
  type('the issues of a project', props);
  props.meta = meta('TWO');
  flushSync();
  vi.advanceTimersByTime(1000);
  expect(navigate).not.toHaveBeenCalled();
});
