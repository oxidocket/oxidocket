// SPDX-License-Identifier: MPL-2.0

import { beforeEach, expect, it, vi } from 'vitest';
vi.mock('../lib/api.js', () => ({ api: { list: vi.fn(), post: vi.fn() } }));

const { api } = await import('../lib/api.js');
const { createProject, loadProjects, projects, resetProjects } = await import('./projects.svelte.js');

const [a, b, c] = ['a', 'b', 'c'].map((id) => ({ id, name: `Project ${id}` }));
const names = () => projects.items.map((p) => p.id).join('');
beforeEach(() => {
  resetProjects();
  vi.clearAllMocks();
});

it('shows a new project once, when a list with it comes first', async () => {
  api.list.mockResolvedValue([a, c]);
  await loadProjects();
  const answer = Promise.withResolvers();
  api.post.mockReturnValueOnce(answer.promise);
  const creating = createProject({});
  api.list.mockResolvedValue([a, b, c]);
  await loadProjects({ force: true });
  answer.resolve(b);
  await creating;
  expect(names()).toBe('abc');
});
it('and when a list from before comes after it', async () => {
  const late = Promise.withResolvers();
  api.list.mockReturnValueOnce(late.promise);
  const loading = loadProjects();
  api.post.mockResolvedValueOnce(b);
  await createProject({});
  expect(names()).toBe('b');
  api.list.mockResolvedValue([a, b]);
  late.resolve([a]);
  await loading;
  expect(names()).toBe('ab');
  expect(api.list).toHaveBeenCalledTimes(2);
});
it('asks again when something changed while it was asking', async () => {
  const late = Promise.withResolvers();
  api.list.mockReturnValueOnce(late.promise);
  const loading = loadProjects();
  loadProjects();
  loadProjects({ force: true });
  api.list.mockResolvedValue([a, b]);
  late.resolve([a]);
  await loading;
  expect(names()).toBe('ab');
  expect(api.list).toHaveBeenCalledTimes(2);
});
