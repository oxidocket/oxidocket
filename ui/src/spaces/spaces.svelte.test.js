// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Creating a space, and its settings.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { modelModals } from '../components/__fixtures__/modal.js';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), list: vi.fn(async () => []), post: vi.fn(), patch: vi.fn(), delete: vi.fn() } }));
vi.mock('../state/live.svelte.js', () => ({ live: { subscribe: () => () => {} }, liveState: { status: 'live' } }));
vi.mock('../state/nav.svelte.js', async (original) => ({ ...(await original()), navigate: vi.fn(), correctAddress: vi.fn() }));

const { api, ApiError } = await import('../lib/api.js');
const { answerConfirm, confirmState } = await import('../state/confirm.svelte.js');
const { correctAddress, navigate } = await import('../state/nav.svelte.js');
const { session } = await import('../state/session.svelte.js');
const { resetSpaces, spaceMeta } = await import('../state/spaces.svelte.js');
const { people } = await import('../state/people.svelte.js');
const { default: CreateSpace } = await import('./CreateSpace.svelte');
const { default: SpaceSettings } = await import('./SpaceSettings.svelte');

const support = { id: 'u', username: 'support', display_name: 'Sam' };
const space = (more = {}) => ({ id: 's1', name: 'sam', owner: support, visibility: 'private', my_role: 'admin', shared_with_me: false, read_only: null, access_expires_at: null, ...more });
const refused = (errors) => new ApiError(422, { status: 422, errors });
/** What the server says about each name. */
let free;
let component;
beforeEach(() => {
  modelModals();
  resetSpaces();
  session.user = support;
  free = () => true;
  api.get.mockImplementation(async (path) => {
    const name = /^\/me\/space\/name\?name=(.*)/.exec(path)?.[1];
    if (name) return { available: free(decodeURIComponent(name)) };
    return path.startsWith('/spaces/') ? space() : [];
  });
});
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
  vi.clearAllMocks();
});
const text = () => (flushSync(), document.body.textContent.replace(/\s+/g, ' '));
const shows = (t) => vi.waitFor(() => expect(text()).toContain(t));
const field = () => document.querySelector('input:not([type=radio])');
const type = (value) => {
  field().value = value;
  field().dispatchEvent(new Event('input', { bubbles: true }));
  flushSync();
};
const press = (label) => [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === label).click();
const start = (screen, props = {}) => {
  component = mount(screen, { target: document.body, props });
  flushSync();
};

describe('creating a personal project', () => {
  it('starts with the username', async () => {
    start(CreateSpace, { open: true });
    await shows('Available. The address will be /u/support');
    expect(text()).not.toContain('suggestion');
  });
  it('suggests a name when the username is not available', async () => {
    free = (name) => name !== 'support';
    start(CreateSpace, { open: true });
    await vi.waitFor(() => (flushSync(), expect(field().value).toBe('support-personal')));
    await shows('this is a suggestion');
  });
  it('says only that a name is not available, whatever the reason', async () => {
    start(CreateSpace, { open: true });
    await shows('Available.');
    for (const reason of ['is already taken', 'is reserved']) {
      api.post.mockRejectedValueOnce(refused({ name: [reason] }));
      press('Create my personal project');
      await shows('This name is not available.');
      expect(text()).not.toMatch(/taken|reserved/);
    }
    free = () => false;
    type('grace');
    await shows('This name is not available.');
  });
  it('opens the space it made', async () => {
    start(CreateSpace, { open: true });
    await shows('Available.');
    api.post.mockResolvedValue(space({ name: 'support' }));
    press('Create my personal project');
    await vi.waitFor(() => expect(navigate).toHaveBeenCalledWith('/u/support'));
    expect(api.post).toHaveBeenCalledWith('/me/space', { name: 'support', visibility: 'private' });
  });
});

describe('the settings of a space', () => {
  beforeEach(async () => {
    const meta = spaceMeta('sam');
    await meta.load({ force: true });
    start(SpaceSettings, { meta });
  });
  it('renames it and corrects the address', async () => {
    type('sam2');
    api.patch.mockResolvedValue(space({ name: 'sam2' }));
    press('Rename');
    await vi.waitFor(() => expect(correctAddress).toHaveBeenCalledWith('/u/sam2?view=settings'));
  });
  it('explains that five names are the most one can give up', async () => {
    type('sam3');
    api.patch.mockRejectedValue(new ApiError(409, { status: 409, type: 'too_many_names' }));
    press('Rename');
    await shows('You gave up five names');
    expect(document.activeElement).toBe(field());
  });
  it('asks before everyone can read it', async () => {
    const [chosen, everyone] = document.querySelectorAll('input[type=radio]');
    everyone.click();
    await vi.waitFor(() => expect(confirmState.request?.title).toContain('Let everyone read'));
    answerConfirm(false);
    await vi.waitFor(() => (flushSync(), expect(chosen.checked).toBe(true)));
    expect(api.patch).not.toHaveBeenCalled();
  });
  it('is honest about administrators', () => {
    expect(text()).toContain('An administrator can open your personal project for an hour');
    expect(text()).toContain('you would get no notification');
  });
});

describe('whom to share it with', () => {
  it('offers everyone but the owner and those who have it already', async () => {
    const person = (id, name) => ({ id, username: id, display_name: name });
    const [bob, eve] = [person('b', 'Bob'), person('e', 'Eve')];
    Object.assign(people, { users: [support, bob, eve], loaded: true });
    api.get.mockImplementation(async (path) => (path.endsWith('/members') ? [{ user: bob, role: 'viewer' }] : space()));
    const meta = spaceMeta('sam');
    await meta.load();
    start(SpaceSettings, { meta });
    document.querySelector('button[aria-label="Choose a person to share with"]').click();
    await vi.waitFor(() => (flushSync(), expect(document.querySelectorAll('[role=option]').length).toBeGreaterThan(0)));
    const offered = [...document.querySelectorAll('[role=option]')].map((o) => o.textContent.replace(/\s+/g, ' ').trim());
    expect(offered).toHaveLength(1);
    expect(offered[0]).toContain('Eve');
  });
});
