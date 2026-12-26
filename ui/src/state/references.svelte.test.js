// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), patch: vi.fn() } }));

const { api } = await import('../lib/api.js');
const { forgetPerson } = await import('../lib/forget.js');
const { flushSync } = await import('svelte');
const { projects } = await import('./projects.svelte.js');
const { session } = await import('./session.svelte.js');
const { issueStore } = await import('./issues.svelte.js');
const { fileLost, isGone, issueRef, noteFiles, pageRef, refsHeard, refsKnown, showRefs } = await import('./references.svelte.js');

const status = (name, category = 'todo') => ({ name, category });
let issues;
let pages;
const refs = (i = [], p = []) => ({ issues: new Set(i), pages: new Set(p) });
const asked = () => api.get.mock.calls.map(([path]) => decodeURIComponent(path));
let stops = [];
const show = (r) => stops.push(showRefs(r));
beforeEach(() => {
  vi.useFakeTimers();
  issues = { 'A-1': { id: 'a1', key: 'A-1', summary: 'First', status: status('Open') } };
  pages = { k7m2qx9a: { id: 'p1', short_id: 'k7m2qx9a', title: 'Install', ancestors: [{ id: 'top' }] } };
  api.get.mockImplementation(async (path) => {
    const q = new URL(path, 'http://x').searchParams;
    const pick = (from, name) => (q.get(name)?.split(',') ?? []).map((id) => from[id]).filter(Boolean);
    return { issues: pick(issues, 'issues'), pages: pick(pages, 'pages') };
  });
});
afterEach(() => {
  stops.forEach((stop) => stop());
  stops = [];
  forgetPerson();
  vi.clearAllMocks();
  vi.useRealTimers();
});
const pass = (ms = 1000) => vi.advanceTimersByTimeAsync(ms);

it('asks once for all that the texts of a screen refer to', async () => {
  show(refs(['A-1', 'A-2'], ['k7m2qx9a']));
  show(refs(['A-1']));
  await pass();
  show(refs(['A-1']));
  await pass();
  expect(asked()).toEqual(['/references?issues=A-1,A-2&pages=k7m2qx9a']);
  expect(issueRef('A-1').summary).toBe('First');
  expect(pageRef('k7m2qx9a').title).toBe('Install');
  // Hidden or never there: the same nothing.
  expect(issueRef('A-2')).toBeNull();
});
it('does not ask again while the answer is on its way', async () => {
  const answer = Promise.withResolvers();
  api.get.mockReturnValueOnce(answer.promise);
  show(refs(['A-1']));
  await pass(50);
  show(refs(['A-1']));
  await pass(50);
  expect(asked()).toHaveLength(1);
  answer.resolve({ issues: [], pages: [] });
});
it('an answer that comes after a newer one changes nothing', async () => {
  const slow = Promise.withResolvers();
  api.get.mockReturnValueOnce(slow.promise);
  show(refs(['A-1']));
  await pass(50);
  issues['A-1'] = { ...issues['A-1'], summary: 'Second' };
  refsHeard({ kind: 'issue.updated', data: { key: 'A-1' } });
  await pass();
  expect(issueRef('A-1').summary).toBe('Second');
  slow.resolve({ issues: [{ ...issues['A-1'], summary: 'First' }], pages: [] });
  await pass();
  expect(issueRef('A-1').summary).toBe('Second');
});
it('asks for a hundred of each at a time', async () => {
  show(refs(Array.from({ length: 150 }, (_, i) => `A-${i + 1}`), ['k7m2qx9a']));
  await pass();
  expect(asked().map((p) => p.split('&')[0].split(',').length)).toEqual([100, 50]);
  expect(asked()[1]).not.toContain('pages');
});
it('says what is looked up, also without an answer', async () => {
  api.get.mockRejectedValueOnce(new Error('offline'));
  const r = refs(['A-1']);
  show(r);
  expect(refsKnown(r)).toBe(false);
  await pass();
  expect(refsKnown(r)).toBe(true);
  expect(issueRef('A-1')).toBeNull();
  // The next text tries again.
  show(refs(['A-1']));
  await pass();
  expect(issueRef('A-1').summary).toBe('First');
});
it('looks again after a while, and shows what it knew meanwhile', async () => {
  show(refs(['A-1']));
  await pass(31_000);
  issues['A-1'] = { ...issues['A-1'], summary: 'Renamed' };
  show(refs(['A-1']));
  expect(issueRef('A-1').summary).toBe('First');
  await pass();
  expect(issueRef('A-1').summary).toBe('Renamed');
});
it('looks again when you come back to the tab, at what is no longer fresh', async () => {
  show(refs(['A-1']));
  await pass();
  document.dispatchEvent(new Event('visibilitychange'));
  await pass();
  expect(asked()).toHaveLength(1);
  delete issues['A-1'];
  await pass(31_000);
  document.dispatchEvent(new Event('visibilitychange'));
  await pass();
  expect(asked()).toHaveLength(2);
  expect(issueRef('A-1')).toBeNull();
});
it('looks again when you lost a project, and not when you signed out', async () => {
  session.user = { id: 'u' };
  projects.items = [{ id: 'a' }, { id: 'b' }];
  flushSync();
  show(refs(['A-1']));
  await pass();
  projects.items = [{ id: 'a' }, { id: 'b' }, { id: 'c' }];
  flushSync();
  await pass();
  expect(asked()).toHaveLength(1);
  delete issues['A-1'];
  projects.items = [{ id: 'b' }, { id: 'c' }];
  flushSync();
  await pass();
  expect(asked()).toHaveLength(2);
  expect(issueRef('A-1')).toBeNull();
  session.user = null;
  projects.items = [];
  flushSync();
  await pass();
  expect(asked()).toHaveLength(2);
});
it('looks again at what an event is about, if a text on the screen refers to it', async () => {
  show(refs(['A-1', 'A-2'], ['k7m2qx9a']));
  const gone = showRefs(refs(['A-3']));
  await pass();
  gone();
  api.get.mockClear();
  const heard = async (kind, data) => {
    api.get.mockClear();
    refsHeard({ kind, data });
    refsHeard({ kind, data });
    await pass();
    return asked();
  };
  expect(await heard('issue.updated', { key: 'A-1' })).toEqual(['/references?issues=A-1']);
  expect(await heard('issue.updated', { key: 'A-3' })).toEqual([]);
  expect(await heard('page.updated', { page_id: 'p1', fields: ['body'] })).toEqual([]);
  expect(await heard('page.updated', { page_id: 'p1', fields: ['title', 'body'] })).toEqual(['/references?pages=k7m2qx9a']);
  expect(await heard('page.moved', { page_id: 'top' })).toEqual(['/references?pages=k7m2qx9a']);
  expect(await heard('page.moved', { page_id: 'other' })).toEqual([]);
  expect(await heard('comment.created', { issue_id: 'a1' })).toEqual([]);
  delete issues['A-1'];
  expect(await heard('revoked', {})).toEqual(['/references?issues=A-1,A-2&pages=k7m2qx9a']);
  expect(issueRef('A-1')).toBeNull();
});
it('shows your own changes at once', async () => {
  show(refs(['A-1']));
  await pass();
  issueStore.put({ id: 'a1', key: 'A-1', summary: 'Mine', status: status('Done', 'done'), updated_at: '2026-01-01T00:00:00Z' });
  expect(issueRef('A-1')).toMatchObject({ summary: 'Mine', status: { name: 'Done' } });
  expect(asked()).toHaveLength(1);
});
it('keeps nothing for the next person, and asks for what the last one still waited for', async () => {
  show(refs(['A-1']));
  await pass();
  // Nobody hears of an answer after signing out (lib/api.js).
  api.get.mockReturnValueOnce(new Promise(() => {}));
  show(refs(['A-9']));
  await pass();
  forgetPerson();
  expect(issueRef('A-1')).toBeNull();
  show(refs(['A-9']));
  await pass();
  expect(asked()).toEqual(['/references?issues=A-1', '/references?issues=A-9', '/references?issues=A-9']);
});

const FILE = '0197f0a2-1111-4abc-8def-0123456789ab';
const OTHER = '0197f0a2-2222-4abc-8def-0123456789ab';
const files = (...ids) => ({ ...refs(), files: new Set(ids) });
describe('files', () => {
  it('are asked about with the rest, and gone if the answer leaves them out', async () => {
    api.get.mockResolvedValue({ issues: [], pages: [], files: [FILE] });
    show({ ...refs(['A-1']), files: new Set([FILE, OTHER]) });
    expect(isGone(OTHER)).toBe(false);
    await pass();
    expect(asked()).toEqual([`/references?issues=A-1&files=${FILE},${OTHER}`]);
    expect([isGone(FILE), isGone(OTHER)]).toEqual([false, true]);
  });
  it.each([
    ['no answer', () => api.get.mockRejectedValue(new Error('offline'))],
    ['an answer that says nothing about files', () => api.get.mockResolvedValue({ issues: [], pages: [] })],
  ])('are not gone for %s', async (_, answers) => {
    answers();
    show(files(FILE));
    await pass();
    expect(refsKnown(files(FILE))).toBe(true);
    expect(isGone(FILE)).toBe(false);
  });
  it('are looked for again by the next text, as they may be there now', async () => {
    api.get.mockResolvedValue({ issues: [], pages: [], files: [] });
    show(files(FILE));
    await pass();
    expect(isGone(FILE)).toBe(true);
    show(files(FILE));
    await pass(3000);
    expect(api.get).toHaveBeenCalledOnce();
    api.get.mockResolvedValue({ issues: [], pages: [], files: [FILE] });
    show(files(FILE));
    await pass();
    expect(isGone(FILE)).toBe(false);
  });
  it.each([
    ['a page, version or ticket', (attachments) => ({ id: 'p', attachments })],
    ['a list of comments', (attachments) => ({ items: [{ id: 'c' }, { id: 'd', attachments }] })],
  ])('are known from the answer that brought the text: %s', async (_, answer) => {
    noteFiles(answer([{ id: FILE, name: 'plan.pdf' }, { id: OTHER, available: false }]));
    expect(refsKnown(files(FILE, OTHER))).toBe(true);
    expect([isGone(FILE), isGone(OTHER)]).toEqual([false, true]);
    // A lookup that says nothing about files takes nothing back.
    await pass(3000);
    api.get.mockResolvedValue({ issues: [], pages: [] });
    show(files(FILE, OTHER));
    await pass();
    expect([isGone(FILE), isGone(OTHER)]).toEqual([false, true]);
    noteFiles(answer([{ id: OTHER, available: true }]));
    expect(isGone(OTHER)).toBe(false);
  });
  it.each([true, false])('that are not listed are unknown, not gone (complete: %s)', (attachments_complete) => {
    noteFiles({ items: [{ attachments: [{ id: OTHER, available: false }], attachments_complete }] });
    expect(refsKnown(files(FILE))).toBe(false);
    expect([isGone(FILE), isGone(OTHER)]).toEqual([false, true]);
  });
  it('are left alone by answers that name none', () => {
    for (const answer of [null, '', [], {}, { attachments: 3 }, { items: [null, { attachments: [null] }] }]) expect(() => noteFiles(answer)).not.toThrow();
  });
  it('can go while the text is on the screen', async () => {
    api.get.mockResolvedValue({ issues: [], pages: [], files: [FILE] });
    show(files(FILE));
    await pass();
    fileLost(FILE);
    expect(isGone(FILE)).toBe(true);
    api.get.mockResolvedValue({ issues: [], pages: [], files: [FILE] });
    refsHeard({ kind: 'member.updated', data: {} });
    await pass();
    expect(isGone(FILE)).toBe(false);
  });
});
