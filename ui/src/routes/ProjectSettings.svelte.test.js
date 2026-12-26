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
const { answerConfirm, confirmState } = await import('../state/confirm.svelte.js');
const { navigate } = await import('../state/nav.svelte.js');
const { toasts } = await import('../state/toasts.svelte.js');
const { default: Board } = await import('./Board.svelte');
const { default: Project } = await import('./Project.svelte');
const { default: Issue } = await import('./Issue.svelte');

let project;
let component;
let n = 0;
beforeEach(() => {
  toasts.items = [];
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
    expect(tabs()).toEqual(['Details', 'Members', 'Files', 'Statuses', 'Workflow', 'Issue types']);
    area('Tickets').focus();
    area('Tickets').click();
    await vi.waitFor(() => expect(tabs()).toEqual(['Details', 'Members', 'Files']));
    expect(api.patch).toHaveBeenCalledExactlyOnceWith(`/projects/${project.key}`, { tickets_enabled: false });
    // The last one cannot be switched off, and says how to.
    expect(document.activeElement).toBe(area('Tickets'));
    expect(area('Pages').disabled).toBe(true);
    expect(document.getElementById(area('Pages').getAttribute('aria-describedby')).textContent).toContain('Turn on tickets first');
  });

  it('can be undone from the confirmation', async () => {
    open(ProjectSettings);
    await shows('Tickets and pages');
    area('Tickets').click();
    await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toBe('Tickets turned off. Nothing was deleted.'));
    await toasts.items.at(-1).action.run();
    expect(api.patch).toHaveBeenLastCalledWith(`/projects/${project.key}`, { tickets_enabled: true });
    await vi.waitFor(() => expect(tabs()).toContain('Workflow'));
    expect(area('Tickets').checked).toBe(true);
  });

  it('keep what is typed in the details, and take what others change', async () => {
    open(ProjectSettings);
    await shows('Tickets and pages');
    const type = (el, value) => {
      el.value = value;
      el.dispatchEvent(new Event('input', { bubbles: true }));
      flushSync();
    };
    const name = document.querySelector('form input');
    const description = document.querySelector('form textarea');
    type(name, 'Half a na');
    // Meanwhile someone else wrote a description.
    project.description = 'By someone else';
    area('Tickets').click();
    await vi.waitFor(() => expect(tabs()).toEqual(['Details', 'Members', 'Files']));
    flushSync();
    expect(name.value).toBe('Half a na');
    expect(description.value).toBe('By someone else');
    // Saved: the form shows what the server kept.
    type(name, ' Manual ');
    document.querySelector('form').requestSubmit();
    await vi.waitFor(() => expect(name.value).toBe('Manual'));
  });

  it('leaving asks about changed details, but not on the way to another tab', async () => {
    open(ProjectSettings);
    await shows('Tickets and pages');
    navigate('/projects');
    expect(confirmState.request).toBeNull();
    const description = document.querySelector('form textarea');
    description.value = 'What it is about';
    description.dispatchEvent(new Event('input', { bubbles: true }));
    navigate(`/projects/${project.key}/settings/members`);
    expect(confirmState.request).toBeNull();
    navigate('/projects');
    expect(confirmState.request?.body).toBe('Your changes to this project are not saved yet.');
    answerConfirm(false);
    document.querySelector('form').requestSubmit();
    await vi.waitFor(() => expect(toasts.items.at(-1)?.message).toBe('Saved'));
    flushSync();
    navigate('/projects');
    expect(confirmState.request).toBeNull();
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
