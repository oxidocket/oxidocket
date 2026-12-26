// SPDX-License-Identifier: MPL-2.0

import { expect, it, vi } from 'vitest';
const paused = vi.hoisted(() => ({ on: false }));
vi.mock('../lib/api.js', () => ({ api: { get: vi.fn(), post: vi.fn(async () => {}) } }));
vi.mock('../state/instance.svelte.js', () => ({ writesPaused: () => paused.on }));

const { api } = await import('../lib/api.js');
const { recordView } = await import('./recent.js');

it('notes what you opened, but not while nothing may be written', async () => {
  paused.on = true;
  await recordView({ page: 'p1' });
  expect(api.post).not.toHaveBeenCalled();
  paused.on = false;
  await recordView({ page: 'p1' });
  expect(api.post).toHaveBeenCalledWith('/search/recent', { page: 'p1' });
});
