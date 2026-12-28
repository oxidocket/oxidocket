// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(async () => []) } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));

const { api } = await import('../lib/api.js');
const { projects } = await import('../state/projects.svelte.js');
const { issueUi } = await import('../state/issueUi.svelte.js');
const { nav } = await import('../state/nav.svelte.js');
const { pageTree } = await import('../state/pageTrees.svelte.js');
const { newPageRefusal, pageCommands, pageMenu } = await import('./actions.svelte.js');

const project = (key, more = {}) => ({ id: key, key, name: `Team ${key}`, my_role: 'member', is_archived: false, tickets_enabled: true, pages_enabled: true, ...more });
beforeEach(() => {
  projects.items = [project('W'), project('V', { my_role: 'viewer' }), project('O', { pages_enabled: false }), project('A', { is_archived: true })];
  projects.status = 'ready';
  issueUi.contextProject = '';
});

it('says why a page cannot be created', () => {
  expect(newPageRefusal('W')).toBeNull();
  expect(newPageRefusal('V')).toContain('only read');
  expect(newPageRefusal('O')).toBe('Pages are off in Team O.');
  expect(newPageRefusal('A')).toContain('archived');
  expect(newPageRefusal('')).toContain('Open a project first');
});

describe('the menu of a page', () => {
  const labels = (canEdit) => pageMenu({ canEdit, base: { project: 'W' } }, { id: 'p', short_id: 'p2345678', title: 'P' }, { href: '/x', rename() {}, trash() {} }).map((i) => i.label).filter(Boolean);
  it('has only reading for viewers', () => expect(labels(false)).toEqual(['Copy permanent link', 'History']));
  it('has everything for members', () => expect(labels(true)).toEqual(['New page inside', 'New page after this', 'Rename', 'Move…', 'Copy permanent link', 'History', 'Move to trash']));
});

it('finds pages of the project in view for the palette', async () => {
  api.get.mockResolvedValue([
    { id: 'a', short_id: 'a2345678', parent_id: null, rank: '1', title: 'Guide', slug: 'guide' },
    { id: 'b', short_id: 'b2345678', parent_id: 'a', rank: '1', title: 'Install', slug: 'install' },
  ]);
  await pageTree('W').load();
  expect(pageCommands('inst')).toEqual([]);
  nav.route = { name: 'page' };
  issueUi.contextProject = 'W';
  expect(pageCommands('inst')).toMatchObject([{ title: 'Install', subtitle: 'in Guide', group: 'Pages' }]);
  expect(pageCommands(' ')).toEqual([]);
});
