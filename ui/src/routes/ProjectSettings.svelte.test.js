// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// The Tickets and Pages switches in the project settings, and what a ticket
// screen shows while tickets are off.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(), patch: vi.fn(), post: vi.fn(), delete: vi.fn() } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));

const { api, ApiError } = await import('../lib/api.js');
const { default: ProjectSettings } = await import('./ProjectSettings.svelte');
const { default: Board } = await import('./Board.svelte');
const { default: Project } = await import('./Project.svelte');
const { default: Issue } = await import('./Issue.svelte');

let project;
let component;
let n = 0;
beforeEach(() => {
  project = { id: 'p', key: `S${++n}`, name: 'Handbook', description: '', visibility: 'private', is_archived: false, my_role: 'admin', tickets_enabled: true, pages_enabled: true };
  api.list.mockImplementation(async () => [{ ...project }]);
  api.get.mockImplementation(async (path) => {
    if (/^\/projects\/\w+$/.test(path)) return { ...project };
    if (path.endsWith('/members')) return [];
    if (path.startsWith('/exports') || path.startsWith('/jobs')) return null;
    if (!project.tickets_enabled) throw new ApiError(404, { type: 'tickets_disabled', status: 404, detail: 'tickets are turned off in this project' });
    if (path.endsWith('/workflow')) return { statuses: [], transitions: [], restricted: false };
    return [];
  });
  api.patch.mockImplementation(async (_, body) => Object.assign(project, body));
});
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
  vi.clearAllMocks();
});

const shows = (what) => vi.waitFor(() => expect(document.body.textContent).toContain(what));
const area = (name) => [...document.querySelectorAll('input[role="switch"]')].find((i) => i.closest('label').textContent.trim() === name);
const tabs = () => [...document.querySelectorAll('nav[aria-label="Project settings sections"] a')].map((a) => a.textContent.trim());
const open = (screen, params = {}) => (component = mount(screen, { target: document.body, props: { params: { key: project.key, ...params } } }));

describe('the area switches', () => {
  it('save at once, and take the ticket settings with them', async () => {
    open(ProjectSettings);
    await shows('Tickets and pages');
    expect(tabs()).toEqual(['Details', 'Members', 'Statuses', 'Workflow', 'Issue types']);
    area('Tickets').focus();
    area('Tickets').click();
    await vi.waitFor(() => expect(tabs()).toEqual(['Details', 'Members']));
    expect(api.patch).toHaveBeenCalledExactlyOnceWith(`/projects/${project.key}`, { tickets_enabled: false });
    // The last one cannot be switched off, and says how to.
    expect(document.activeElement).toBe(area('Tickets'));
    expect(area('Pages').disabled).toBe(true);
    expect(document.getElementById(area('Pages').getAttribute('aria-describedby')).textContent).toContain('Turn on tickets first');
  });

  it('go back and say why when the server refuses', async () => {
    api.patch.mockRejectedValue(new ApiError(422, { errors: { pages_enabled: ['a project needs tickets or pages'] } }));
    open(ProjectSettings);
    await shows('Tickets and pages');
    area('Pages').click();
    await shows('a project needs tickets or pages');
    flushSync();
    expect(area('Pages').checked).toBe(true);
  });
});

describe('a direct link while tickets are off', () => {
  beforeEach(() => (project.tickets_enabled = false));

  it.each([
    ['a board', Board, { board: 'b1' }],
    ['the issue list', Project, {}],
    ['a ticket settings tab', ProjectSettings, { tab: 'workflow' }],
  ])('%s says so, and an admin can turn them on', async (_, screen, params) => {
    open(screen, params);
    await shows('Tickets are off in Handbook');
    expect(document.querySelector(`a[href="/projects/${project.key}/settings#areas"]`)).toBeTruthy();
    expect(document.body.textContent).not.toContain('Create issue');
    expect(document.querySelectorAll('h1')).toHaveLength(1);
  });

  it('an issue says so, and others learn whom to ask', async () => {
    project.my_role = 'member';
    component = mount(Issue, { target: document.body, props: { params: { key: `${project.key}-1` } } });
    await shows('Tickets are off in Handbook');
    await shows('A project admin can turn them back on.');
    expect(document.querySelector('a[href*="/settings"]')).toBeNull();
  });
});
