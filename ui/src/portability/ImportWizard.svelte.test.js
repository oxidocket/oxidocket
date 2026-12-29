// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// What is imported is what was reviewed.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), post: vi.fn(), list: vi.fn(async () => []) } }));

const { api, ApiError } = await import('../lib/api.js');
const { default: ImportWizard } = await import('./ImportWizard.svelte');
const { session } = await import('../state/session.svelte.js');

let component;
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
  sessionStorage.clear();
  vi.clearAllMocks();
});
const text = () => (flushSync(), document.body.textContent.replace(/\s+/g, ' '));
const importButton = () => [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'Import');
const plan = (more = {}) => ({ id: 'i1', source: 'oxidocket', scope: 'instance', archive_created_at: '2026-12-01T10:00:00Z', expires_at: '2026-12-02T10:00:00Z', projects: [], users: [], errors: [], warnings: [], counts: {}, privileges: {}, settings_changes: {}, ready: true, fingerprint: 'f1', ...more });

it('says which plan was reviewed, and shows the new one if the settings changed since', async () => {
  api.get.mockResolvedValue(plan());
  component = mount(ImportWizard, { target: document.body, props: { importId: 'i1', jobId: null, go: vi.fn() } });
  await vi.waitFor(() => (flushSync(), expect(importButton()?.disabled).toBe(false)));
  api.post.mockImplementation(async (path) => {
    if (path.endsWith('/plan')) return plan({ fingerprint: 'f2', warnings: [{ code: 'signup_open', message: 'the archived settings open sign-up' }] });
    throw new ApiError(409, { status: 409, detail: 'The settings changed since you looked. Review the import again.' });
  });
  importButton().click();
  await vi.waitFor(() => expect(text()).toContain('The archived settings open sign-up'));
  expect(text()).toContain('The settings changed since you looked. Review the import again.');
  // Above the plan, where the reader is taken: not below it, out of sight.
  expect(text().indexOf('The settings changed')).toBeLessThan(text().indexOf('Ready to import'));
  await vi.waitFor(() => expect(document.activeElement.textContent).toBe('Review the plan'));
  importButton().click();
  await vi.waitFor(() => expect(api.post.mock.calls.filter(([path]) => path === '/imports/i1/apply').map(([, options]) => options)).toEqual([{ fingerprint: 'f1' }, { fingerprint: 'f2' }]));
});

it('says after the import nothing about choices that are over', async () => {
  const warnings = [{ code: 'matched_by_username', message: 'matched to the account kim by username only: there is no email to confirm it is the same person; check it, or map this user with user_mapping' }];
  api.get.mockImplementation(async (path) => (path.startsWith('/jobs/') ? { id: 'j1', status: 'succeeded', progress: 1, result: { projects: [], warnings } } : plan()));
  component = mount(ImportWizard, { target: document.body, props: { importId: 'i1', jobId: 'j1', go: vi.fn() } });
  await vi.waitFor(() => expect(text()).toContain('Matched to the account kim by username only: there is no email to confirm it is the same person.'));
  expect(text()).not.toContain('under People');
});

describe('a personal project', () => {
  const ada = (more = {}) => ({ archive_id: 'a1', username: 'ada', display_name: 'Ada', email: null, action: 'create_placeholder', matched_by: null, local_id: 'a1', local_username: 'ada', local_email: null, ...more });
  const inactive = { code: 'space_owner_inactive', message: 'the personal project of ada goes to a new account that nobody can sign on to yet: activate it, or map its owner to an existing account with user_mapping' };
  const spacePlan = (more = {}) => plan({ scope: 'space', spaces: [{ owner: 'ada', imported: true }], users: [ada()], warnings: [inactive], ...more });
  const open = (props = {}) => (component = mount(ImportWizard, { target: document.body, props: { importId: 'i1', jobId: null, go: vi.fn(), ...props } }));
  /** The screen after an import whose job says `result`. */
  async function imported(result) {
    api.get.mockImplementation(async (path) => (path.startsWith('/jobs/') ? { id: 'j1', status: 'succeeded', progress: 1, result: { spaces: 1, projects: [], warnings: [inactive], users_created: [], ...result } } : spacePlan()));
    open({ jobId: 'j1' });
    await vi.waitFor(() => expect(text()).toContain('Imported'));
    await vi.waitFor(() => expect(text()).toContain('The personal project'));
  }
  const links = () => [...document.querySelectorAll('.actions a')].map((a) => [a.textContent.trim(), a.getAttribute('href')]);

  it('asks who gets it, and sends who was chosen', async () => {
    api.get.mockImplementation(async (path) => (path.startsWith('/users') ? [{ id: 'g', username: 'grace', display_name: 'Grace' }] : spacePlan()));
    api.post.mockResolvedValue(spacePlan({ users: [ada({ action: 'match', matched_by: 'override', local_id: 'g', local_username: 'grace' })], warnings: [] }));
    open();
    await vi.waitFor(() => expect(text()).toContain('Owner of the personal project'));
    expect(text()).toContain('or choose an existing account for its owner under People');
    const search = document.querySelector('[type=search]');
    search.value = 'gra';
    search.dispatchEvent(new Event('input', { bubbles: true }));
    await vi.waitFor(() => (flushSync(), document.querySelector('[aria-label="Matching accounts"] button').click()));
    await vi.waitFor(() => expect(api.post).toHaveBeenCalledWith('/imports/i1/plan', { user_mapping: { a1: 'g' } }));
    await vi.waitFor(() => expect(text()).not.toContain('nobody can sign on to'));
    expect(text()).toContain('Another account: Grace');
  });
  it('says what helps when that account has one already', async () => {
    api.get.mockResolvedValue(spacePlan({ spaces: [{ owner: 'ada', imported: false }], users: [ada({ action: 'match', matched_by: 'email', local_id: 'l', local_username: 'ada.l' })], ready: false, warnings: [], errors: [{ code: 'space_owner_has_one', message: 'the personal project of ada cannot be imported: the account that would get it has a personal project' }] }));
    open();
    await vi.waitFor(() => expect(text()).toContain('Nobody can have two. Under People above, choose another account or a new one.'));
    expect(text()).not.toContain('left out');
  });
  it('says after the import what can still be done, and leads to the new account', async () => {
    await imported({ user_map: { a1: 'n1' }, users_created: [{ id: 'n1', archive_id: 'a1', archive_username: 'ada', username: 'ada' }] });
    expect(text()).not.toContain('under People');
    expect(text()).toContain('belongs to the new account ada');
    // Said once.
    expect(text().match(/sign on/g)).toHaveLength(1);
    expect(links()).toEqual([['Open the account', '/admin/users?user=n1'], ['See all personal projects', '/admin/spaces']]);
  });
  it('says first who has the space and leads there, then names the accounts, folded if they are many', async () => {
    const made = (n) => Array.from({ length: n }, (_, i) => ({ id: `n${i + 1}`, archive_id: `a${i + 1}`, archive_username: `p${i + 1}`, username: `p${i + 1}` }));
    await imported({ user_map: { a1: 'n1' }, users_created: made(11) });
    const order = [...document.querySelectorAll('.arrived, .actions, .result')].map((el) => el.classList[0]);
    expect(order).toEqual(['arrived', 'actions', 'result']);
    const folded = document.querySelector('.result details');
    expect(folded.open).toBe(false);
    expect(folded.querySelector('summary').textContent).toBe('Show the names');
    expect(folded.querySelectorAll('li')).toHaveLength(11);
    unmount(component);
    document.body.innerHTML = '';
    await imported({ user_map: { a1: 'n1' }, users_created: made(10) });
    expect(document.querySelector('.result details')).toBeNull();
    expect(document.querySelectorAll('.result li')).toHaveLength(10);
  });
  it('leads to the account that got it', async () => {
    await imported({ user_map: { a1: 'g' }, warnings: [] });
    expect(links()).toEqual([['Open the account', '/admin/users?user=g'], ['See all personal projects', '/admin/spaces']]);
  });
  it('leads to the space if it is your own', async () => {
    session.user = { id: 'me', username: 'root' };
    api.list.mockResolvedValue([{ id: 's', name: 'root', owner: { id: 'me' } }]);
    await imported({ user_map: { a1: 'me' }, warnings: [] });
    await vi.waitFor(() => expect(links()).toEqual([['Open your personal project', '/u/root']]));
    session.user = null;
  });
  it('leads nowhere else while your own space is not there yet', async () => {
    session.user = { id: 'me', username: 'root' };
    api.list.mockResolvedValue([]);
    await imported({ user_map: { a1: 'me' }, warnings: [] });
    await vi.waitFor(() => expect(api.list).toHaveBeenCalled());
    expect(text()).toContain('The personal project is yours.');
    expect(links()).toEqual([]);
    session.user = null;
  });
  it('promises no choice where there is none', async () => {
    const hint = 'Whoever you choose gets the personal project';
    api.get.mockResolvedValue(spacePlan({ users: [ada({ action: 'match', matched_by: 'id' })], warnings: [] }));
    open();
    await vi.waitFor(() => expect(text()).toContain('The personal project goes back to ada'));
    expect(text()).not.toContain(hint);
    unmount(component);
    document.body.innerHTML = '';
    api.get.mockResolvedValue(spacePlan());
    open();
    await vi.waitFor(() => expect(text()).toContain(hint));
  });
});
