// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Links from an issue: into itself, and to other issues.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { fakeLayout } from '../../editor/testing.js';
vi.mock('../../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), post: vi.fn(), patch: vi.fn() } }));

const { api } = await import('../../lib/api.js');
const { correctAddress, nav, navigate, startRouter } = await import('../../state/nav.svelte.js');
const { session } = await import('../../state/session.svelte.js');
const { default: IssuePanel } = await import('../IssuePanel.svelte');
const { default: Links } = await import('./Links.svelte');
const { default: SubIssues } = await import('./SubIssues.svelte');
const { default: Timeline } = await import('./Timeline.svelte');

const ada = { id: 'u1', username: 'ada', display_name: 'Ada', avatar_url: null };
const idOf = (n) => `0197f0a2-1111-4abc-8def-${String(n).padStart(12, '0')}`;
const comments = (n) => Array.from({ length: n }, (_, i) => ({ kind: 'comment', id: idOf(i + 1), at: '2026-01-01T00:00:00Z', actor: ada, body: `Comment ${i + 1}` }));
const type = { id: 't1', name: 'Epic', icon: 'check', color: '#888888', level: 1 };
const status = { id: 's1', name: 'Open', category: 'todo', position: 0 };
const issue = { id: 'i1', key: 'OXI-1', project_key: 'OXI', summary: 'One', description: 'See [this](/issues/OXI-2).', type, status, priority: 'medium', labels: [], assignee: null, reporter: ada, parent: null, due_date: null, estimate: null, created_at: '2026-01-01T00:00:00Z', updated_at: '2026-01-02T00:00:00Z' };
const meta = { key: 'OXI', types: [type], canEdit: false, canContribute: false, isAdmin: false, project: { id: 'p1' } };

let app;
let list;
let went;
const props = $state({ issue, meta, rev: 0 });
beforeAll(() => {
  fakeLayout();
  window.matchMedia ??= () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
  window.scrollTo = () => {};
  Object.assign(session, { status: 'authed', user: { ...ada, id: 'u2', is_admin: false } });
  startRouter();
});
beforeEach(() => {
  went = [];
  Element.prototype.scrollIntoView = function () { went.push(this.id); };
  api.get.mockImplementation(async (path) => (/\/activity/.test(path) ? { items: list, next_cursor: null } : /\/issues\?|children/.test(path) ? { items: [], next_cursor: null } : []));
});
afterEach(async () => {
  await unmount(app);
  document.body.replaceChildren();
});
const settle = async () => {
  for (let i = 0; i < 4; i++) await new Promise((r) => setTimeout(r)), flushSync();
};
/** Where the view went since the last look. */
const places = async () => (await settle(), went.splice(0));
const el = (n) => document.getElementById(`comment-${idOf(n)}`);
const at = (n) => `/issues/OXI-1#comment-${idOf(n)}`;
async function back() {
  const popped = new Promise((r) => addEventListener('popstate', r, { once: true }));
  history.back();
  await popped;
}
/** A click on a link that stands anywhere on the screen. */
function follow(href) {
  const a = document.body.appendChild(Object.assign(document.createElement('a'), { href }));
  a.click();
  a.remove();
}
async function show(n, address = '/issues/OXI-1') {
  list = comments(n);
  navigate(address);
  app = mount(Timeline, { target: document.body, props });
  await vi.waitFor(() => (flushSync(), expect(el(n)).not.toBeNull()));
}

describe('a link to a comment of the issue one reads', () => {
  it('leads there each time, also when the address stays the same', async () => {
    await show(3);
    for (let i = 0; i < 3; i++) {
      follow(at(2));
      expect(await places()).toEqual([`comment-${idOf(2)}`]);
      expect(document.activeElement).toBe(el(2));
      expect(el(2).classList).toContain('flash');
      document.activeElement.blur();
    }
  });
  it('leads there again after Back, which itself returns to where one was', async () => {
    await show(3);
    follow(at(2));
    await places();
    await back();
    expect(await places()).toEqual([]);
    follow(at(2));
    expect(await places()).toEqual([`comment-${idOf(2)}`]);
  });
  it('Back soon after it is not pulled to the comment again', async () => {
    await show(3);
    follow(at(2));
    await places();
    await back();
    await new Promise((r) => setTimeout(r, 1100)); // `keepInView` looks again after 400 and 1000 ms
    expect(went).toEqual([]);
  });
  it('leads there once: not again when the timeline changes, or the path is corrected', async () => {
    await show(3, at(2));
    expect(await places()).toEqual([`comment-${idOf(2)}`]);
    list = comments(4);
    props.rev++;
    await vi.waitFor(() => (flushSync(), expect(el(4)).not.toBeNull()));
    correctAddress('/issues/oxi-1');
    expect(nav.corrected).toBe(true);
    expect(await places()).toEqual([]);
  });
  it('waits for a comment that is on its way', async () => {
    await show(3, at(4));
    expect(await places()).toEqual([]);
    list = comments(4);
    props.rev++;
    await vi.waitFor(() => (flushSync(), expect(el(4)).not.toBeNull()));
    expect(await places()).toEqual([`comment-${idOf(4)}`]);
  });
  it('shows one from before the latest 50 first', async () => {
    await show(120);
    expect(el(5)).toBeNull();
    follow(at(5));
    expect(await places()).toEqual([`comment-${idOf(5)}`]);
  });
  it('keeps an old one on the screen when new comments come in', async () => {
    await show(120, at(60));
    list = comments(125);
    props.rev++;
    await vi.waitFor(() => (flushSync(), expect(el(125)).not.toBeNull()));
    expect(el(60)).not.toBeNull();
  });
  it('shows one that the filter hides', async () => {
    await show(120);
    [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === 'History').click();
    await settle();
    expect(el(120)).toBeNull();
    follow(at(5));
    expect(await places()).toEqual([`comment-${idOf(5)}`]);
  });
  it('Back from elsewhere finds the older comments there again, without a jump', async () => {
    await show(120, at(5));
    await places();
    navigate('/elsewhere');
    await unmount(app);
    await back();
    app = mount(Timeline, { target: document.body, props });
    await vi.waitFor(() => (flushSync(), expect(el(5)).not.toBeNull()));
    expect(await places()).toEqual([]);
  });
});

describe('a link to another issue', () => {
  const other = { ...issue, id: 'i2', key: 'OXI-2', summary: 'Two', parent: { id: 'i1', key: 'OXI-1' } };
  it.each([
    ['Links', Links, () => [{ id: 'l1', kind: 'blocks', issue: other }]],
    ['SubIssues', SubIssues, () => ({ items: [other], next_cursor: null })],
  ])('opens it beside the list of its project (%s)', async (_, Section, answer) => {
    navigate('/projects/OXI');
    api.get.mockImplementation(async () => answer());
    app = mount(Section, { target: document.body, props });
    const link = await vi.waitFor(() => (flushSync(), document.querySelector('a[href="/issues/OXI-2"]') ?? Promise.reject(new Error('no link'))));
    link.click();
    expect(location.pathname + location.search).toBe('/projects/OXI?issue=OXI-2');
  });
});

it('a link in the description that closes the issue does not start an edit of it', async () => {
  const panel = $state({ issueKey: issue.key, onclose() {} });
  const warn = vi.spyOn(console, 'warn');
  api.get.mockImplementation(async (path) => {
    if (/\/activity|\/issues\?/.test(path)) return { items: [], next_cursor: null };
    if (/\/workflow$/.test(path)) return { statuses: [status], transitions: [], restricted: false, version: 1 };
    if (/^\/projects\/OXI$/.test(path)) return { id: 'p1', key: 'OXI', name: 'Oxi', my_role: 'member', is_archived: false };
    return /^\/issues\/OXI-1$/.test(path) ? issue : [];
  });
  app = mount(IssuePanel, { target: document.body, props: panel });
  const link = await vi.waitFor(() => {
    flushSync();
    expect([...document.querySelectorAll('button')].some((b) => b.getAttribute('aria-label') === 'Edit description')).toBe(true);
    return document.querySelector('.markdown a[href="/issues/OXI-2"]') ?? Promise.reject(new Error('no link'));
  });
  link.addEventListener('click', () => flushSync(() => (panel.issueKey = null)));
  link.click();
  expect(document.querySelector('.markdown')).toBeNull();
  expect(warn.mock.calls.flat().join(' ')).not.toContain('derived_inert');
  warn.mockRestore();
});
