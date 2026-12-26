// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fakeLayout } from '../editor/testing.js';
vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn() } }));

const { api } = await import('../lib/api.js');
const { forgetPerson } = await import('../lib/forget.js');
const { refsHeard } = await import('../state/references.svelte.js');
const { nav, navigate } = await import('../state/nav.svelte.js');
const { default: Markdown } = await import('../issues/Markdown.svelte');
const { default: PageText } = await import('../pages/PageText.svelte');

let issues;
let pages;
let app;
const card = (title) => ({ id: 'p1', short_id: 'k7m2qx9a', title, path: '/projects/OPS/pages/install-k7m2qx9a', project: { id: 'x', key: 'OPS', name: 'Operations' }, space: null, ancestors: [{ id: 'r', short_id: 'r2345678', title: 'Runbooks', slug: 'runbooks' }] });
beforeEach(() => {
  fakeLayout();
  issues = { 'OXI-4': { id: 'i4', key: 'OXI-4', summary: 'Rotate the keys', status: { name: 'In progress', category: 'in_progress' } } };
  pages = { k7m2qx9a: card('Install guide') };
  api.get.mockImplementation(async (path) => {
    const q = new URL(path, 'http://x').searchParams;
    const pick = (from, name) => (q.get(name)?.split(',') ?? []).map((id) => from[id]).filter(Boolean);
    return { issues: pick(issues, 'issues'), pages: pick(pages, 'pages') };
  });
});
afterEach(async () => {
  await unmount(app);
  document.body.replaceChildren();
  forgetPerson();
  vi.clearAllMocks();
});
const box = () => (flushSync(), document.querySelector('.markdown'));
const settle = async (ms = 60) => {
  await new Promise((done) => setTimeout(done, ms));
  flushSync();
};
async function show(source, Text = Markdown, more = {}) {
  app = mount(Text, { target: document.body, props: { source, ...more } });
  flushSync();
  const before = box().innerHTML;
  await settle();
  return before;
}

describe('a text shows what it refers to', () => {
  it('an issue key: with its title and status, as a link', async () => {
    await show('See OXI-4, please.');
    const a = box().querySelector('a.ref-issue');
    expect(box().textContent.trim()).toBe('See OXI-4 Rotate the keys In progress, please.');
    expect(a.getAttribute('href')).toBe('/issues/OXI-4');
    expect(a.className).toContain('is-doing');
    expect(a.title).toBe('OXI-4 Rotate the keys (In progress)');
  });
  it.each(['/p/k7m2qx9a', `${location.origin}/p/k7m2qx9a`])('a link to a page: with its title now, and where it is (%s)', async (href) => {
    await show(`See [the old name](${href}).`);
    const a = box().querySelector('a.ref-page');
    expect(box().textContent.trim()).toBe('See Install guide.');
    expect(a.getAttribute('href')).toBe(href);
    expect(a.title).toBe('Install guide (Operations / Runbooks)');
    expect(a.hasAttribute('target')).toBe(false);
  });
  it('a table is sorted by the titles that it shows, also when they change', async () => {
    pages.a2345678 = { ...card('Alpha'), id: 'p2', short_id: 'a2345678' };
    await show('| Page | x |\n|---|---|\n| [a](/p/k7m2qx9a) | 1 |\n| [z](/p/a2345678) | 2 |\n| Beta | 3 |');
    await vi.waitFor(() => expect(document.querySelector('.md-sort')).not.toBeNull());
    const names = () => (flushSync(), [...box().querySelectorAll('tbody tr')].map((r) => r.cells[0].textContent.trim()));
    document.querySelector('.md-sort').click();
    expect(names()).toEqual(['Alpha', 'Beta', 'Install guide']);
    pages.a2345678.title = 'Zulu';
    refsHeard({ kind: 'page.updated', data: { id: 'p2' }, page_id: 'p2', id: 'p2' });
    refsHeard({ kind: 'resync' });
    await vi.waitFor(() => expect(names()).toEqual(['Beta', 'Install guide', 'Zulu']));
  });
  it('a table sorts titles as words, though the links were written as numbers', async () => {
    pages.a2345678 = { ...card('Alpha 3'), id: 'p2', short_id: 'a2345678' };
    const answer = Promise.withResolvers();
    api.get.mockReturnValueOnce(answer.promise);
    await show('| Page | x |\n|---|---|\n| [1](/p/k7m2qx9a) | 1 |\n| [2](/p/a2345678) | 2 |\n| [3](/p/b2345678) | 3 |');
    await vi.waitFor(() => expect(document.querySelector('.md-sort')).not.toBeNull());
    const status = () => (flushSync(), document.querySelector('[role=status]').textContent);
    document.querySelector('.md-sort').click();
    expect(status()).toContain('smallest first');
    answer.resolve({ issues: [], pages: [pages.k7m2qx9a, pages.a2345678, { ...card('Beta'), id: 'p3', short_id: 'b2345678' }] });
    await settle();
    expect([...box().querySelectorAll('tbody tr')].map((r) => r.cells[0].textContent.trim())).toEqual(['Alpha 3', 'Beta', 'Install guide']);
  });
  it('leaves everything else as it was written', async () => {
    const before = await show(['`OXI-4` OXI-5 [gone](/p/zzzzzzz2) [OXI-4](https://x.example) https://x.example/OXI-4', '', '```', 'OXI-4', '```'].join('\n'));
    expect(box().innerHTML).toBe(before);
  });
  it('keeps your words where they say more than the page', async () => {
    await show('[this part](/p/k7m2qx9a#setup) [`cmd`](/p/k7m2qx9a) ![x](/p/k7m2qx9a)');
    expect(box().textContent).toContain('this part');
    expect(box().querySelector('code').textContent).toBe('cmd');
    expect(box().querySelector('.ref')).toBeNull();
  });
  it('keeps the words of headings, which are linked by them, and of tables', async () => {
    await show('## Fix OXI-4 as in [the guide](/p/k7m2qx9a)\n\n| Key |\n| --- |\n| OXI-4 |', PageText);
    const h = box().querySelector('h2');
    expect(h.textContent).toContain('Fix OXI-4 as in the guide');
    expect(h.id).toMatch(/fix-oxi-4-as-in-the-guide$/);
    expect(h.querySelector('a.ref-issue').title).toContain('Rotate the keys');
    expect(box().querySelector('td').textContent).toBe('OXI-4');
    expect(box().querySelector('td a.ref-issue')).not.toBeNull();
  });
  it('nowhere where that is not wanted', async () => {
    await show('See OXI-4', Markdown, { references: false });
    expect(api.get).not.toHaveBeenCalled();
    expect(box().querySelector('.ref')).toBeNull();
  });
});

it('a title is never read as HTML', async () => {
  const evil = '<img src=x onerror=alert(1)> **b** \u202Eevil';
  issues['OXI-4'].summary = evil;
  issues['OXI-4'].status.name = '<b>x</b>';
  pages.k7m2qx9a = card(evil);
  await show('OXI-4 and [x](/p/k7m2qx9a)');
  expect(box().querySelector('img, b, strong')).toBeNull();
  expect(box().textContent).toContain('<img src=x onerror=alert(1)> **b** evil');
  expect(box().textContent).not.toContain('\u202E');
});
it('cuts a long title, and has all of it in the tooltip', async () => {
  issues['OXI-4'].summary = 'word '.repeat(60).trim();
  await show('OXI-4');
  expect(box().querySelector('.ref-title').textContent.length).toBeLessThanOrEqual(80);
  expect(box().querySelector('.ref').title).toContain(issues['OXI-4'].summary);
});
it('follows changes, and is the text as written again when it is gone', async () => {
  const before = await show('See OXI-4 and [the guide](/p/k7m2qx9a) now.');
  issues['OXI-4'] = { ...issues['OXI-4'], summary: 'Renamed', status: { name: 'Done', category: 'done' } };
  refsHeard({ kind: 'issue.updated', data: { key: 'OXI-4' } });
  await settle(480);
  expect(box().textContent).toContain('OXI-4 Renamed Done');
  issues = {};
  pages = {};
  refsHeard({ kind: 'revoked' });
  await settle(480);
  expect(box().innerHTML).toBe(before);
});
it('waits a moment before it shows a text whose chips are not known, and never long', async () => {
  const answer = Promise.withResolvers();
  api.get.mockReturnValueOnce(answer.promise);
  await show('See OXI-4');
  expect(box().classList.contains('waits')).toBe(true);
  await settle(260);
  expect(box().classList.contains('waits')).toBe(false);
  expect(box().textContent).toBe('See OXI-4\n');
  answer.resolve({ issues: Object.values(issues), pages: [] });
  await settle();
  expect(box().textContent).toContain('Rotate the keys');
  // The next one has them at once.
  await unmount(app);
  app = mount(Markdown, { target: document.body, props: { source: 'And OXI-4' } });
  expect(box().classList.contains('waits')).toBe(false);
  expect(box().textContent).toContain('Rotate the keys');
});
it('shows it as soon as they are known', async () => {
  await show('See OXI-4');
  expect(box().textContent).toContain('Rotate the keys');
  expect(box().classList.contains('waits')).toBe(false);
});
it('does not wait for a text that refers to nothing', async () => {
  await show('Nothing here, not even UTF-8 in `code`.'.replace('UTF-8', 'utf-8'));
  expect(api.get).not.toHaveBeenCalled();
  expect(box().classList.contains('waits')).toBe(false);
});
it('opens an issue beside the page you read, and leaves other clicks to the browser', async () => {
  history.replaceState(null, '', '/p/r2345678');
  Object.assign(nav, { route: { name: 'page' }, path: '/p/r2345678', params: { id: 'r2345678' }, query: {} });
  await show('See OXI-4');
  const click = (more) => {
    const e = new MouseEvent('click', { bubbles: true, cancelable: true, button: 0, ...more });
    box().querySelector('.ref-title').dispatchEvent(e);
    return e.defaultPrevented;
  };
  addEventListener('click', (e) => e.metaKey && e.preventDefault(), { once: true });
  click({ metaKey: true });
  expect(location.search).toBe('');
  expect(click()).toBe(true);
  expect(location.pathname + location.search).toBe('/p/r2345678?issue=OXI-4');
  navigate('/', { force: true });
});
