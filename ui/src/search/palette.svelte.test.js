// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// The palette asks for tickets and pages apart, and never piles up requests:
// each person has two search slots on the server, and one that was called off
// keeps its slot until its statement ends.
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn(), post: vi.fn(async () => {}) } }));
vi.mock('../state/nav.svelte.js', async (original) => ({ ...(await original()), navigate: vi.fn() }));

const { api } = await import('../lib/api.js');
const { navigate } = await import('../state/nav.svelte.js');
const { forgetPerson } = await import('../lib/forget.js');
const { paletteSearch } = await import('./palette.svelte.js');

const page = (id, title) => ({ id, short_id: 'p4x8w2nc', title, path: `/projects/OPS/pages/${id}`, project: { id: 'p', key: 'OPS', name: 'Operations' }, space: null, ancestors: [] });
const issue = (key, summary) => ({ id: `i-${key}`, key, summary, status: { name: 'To Do' } });
const hits = { issues: [{ issue: issue('OXI-4', 'Backup fails'), matched: 'summary' }], projects: [] };
const pages = { pages: [{ page: page('g1', 'Backups'), matched: 'title', snippet: null }, { page: page('g2', 'Nightly'), matched: 'body', snippet: 'the **backup** runs' }], pages_incomplete: false };

/** Every search that is under way, to be answered by hand. */
let asked;
beforeEach(() => {
  vi.useFakeTimers();
  asked = [];
  api.get.mockImplementation((path) => {
    if (!path.startsWith('/search?')) return Promise.resolve({ items: [], pages: [], order: [] });
    return new Promise((resolve, reject) => {
      const q = new URLSearchParams(path.split('?')[1]);
      asked.push({ q: q.get('q'), kinds: q.get('kinds') ?? 'issues', answer: (res) => resolve({ query: q.get('q'), issues: [], projects: [], pages: [], ...res }), fail: () => reject(new Error('429')) });
    });
  });
  forgetPerson();
  paletteSearch.opened();
});
afterEach(() => vi.useRealTimers());
const type = async (q) => (paletteSearch.request(q), await vi.advanceTimersByTimeAsync(200));
const settle = () => vi.advanceTimersByTimeAsync(0);
const under = (kinds) => asked.filter((a) => a.kinds === kinds);
const groups = (q, opts) => paletteSearch.sections(q, opts).sections.map((s) => [s.group, s.items.map((i) => i.command.title)]);

it('shows tickets without waiting for pages, and pages below them', async () => {
  await type('backup');
  under('issues')[0].answer(hits);
  await settle();
  expect(groups('backup').map((g) => g[0])).toEqual(['Matching issues', 'Search everywhere']);
  under('pages')[0].answer(pages);
  await settle();
  expect(groups('backup').slice(0, 2)).toEqual([['Matching issues', ['Backup fails']], ['Matching pages', ['Backups', 'Nightly']]]);
});

it('holds pages back until the tickets are there, so that nothing moves down under the hand', async () => {
  await type('backup');
  under('pages')[0].answer(pages);
  await settle();
  expect(groups('backup')).toEqual([]);
  under('issues')[0].fail();
  await settle();
  expect(groups('backup')[0][0]).toBe('Matching pages');
  expect(paletteSearch.sections('backup').note).toContain('Issues could not be searched');
});

it('never has more than one request of a kind under way, and then asks for the newest', async () => {
  for (const q of ['ba', 'bac', 'back', 'backu', 'backup']) await type(q);
  expect(asked.map((a) => [a.kinds, a.q])).toEqual([['issues', 'ba'], ['pages', 'ba']]);
  under('issues')[0].answer(hits);
  await settle();
  // The slow one does not hold up the other.
  expect(asked.map((a) => [a.kinds, a.q]).slice(2)).toEqual([['issues', 'backup']]);
  expect(groups('backup')).toEqual([]);
  under('issues')[1].answer(hits);
  await settle();
  expect(groups('backup')[0][1]).toEqual(['Backup fails']);
  under('pages')[0].answer(pages);
  await settle();
  expect(under('pages').at(-1).q).toBe('backup');
});

it('asks nothing for a single letter, or after the palette was emptied', async () => {
  await type('b');
  paletteSearch.request('backup');
  await type('');
  expect(asked).toEqual([]);
});

it('says so calmly when pages may be missing', async () => {
  await type('backup');
  under('issues')[0].answer(hits);
  under('pages')[0].answer({ ...pages, pages_incomplete: true });
  await settle();
  expect(paletteSearch.sections('backup').note).toBe('There may be more pages. Another word helps to find them.');
  expect(paletteSearch.sections('backups').note).toBe('');
});

it('knows when it is still looking', async () => {
  await type('backup');
  expect(paletteSearch.sections('backup').looking).toBe(true);
  under('issues')[0].answer(hits);
  await settle();
  expect(paletteSearch.sections('backup').looking).toBe(true);
  under('pages')[0].answer(pages);
  await settle();
  expect(paletteSearch.sections('backup').looking).toBe(false);
  expect(paletteSearch.sections('b').looking).toBe(false);
});

it('says where a page is and shows the words found in it', async () => {
  await type('backup');
  under('issues')[0].answer(hits);
  under('pages')[0].answer(pages);
  await settle();
  const [, found] = paletteSearch.sections('backup', { knownPages: new Set(['g1']) }).sections;
  expect(found.items).toHaveLength(1);
  const { command } = found.items[0];
  expect(command).toMatchObject({ title: 'Nightly', subtitle: 'Operations', icon: 'page', transient: true });
  expect(command.snippet).toEqual([{ text: 'the ', match: false }, { text: 'backup', match: true }, { text: ' runs', match: false }]);
  command.run();
  expect(navigate).toHaveBeenCalledWith('/projects/OPS/pages/g2');
});

it('offers what you viewed last, tickets and pages in one order, but not what is on the screen', async () => {
  history.replaceState(null, '', '/projects/OPS/pages/g2');
  api.get.mockImplementation(async (path) => (path.startsWith('/search/recent') ? { items: [issue('OXI-4', 'Backup fails')], pages: [page('g1', 'Backups'), page('g2', 'Nightly')], order: ['g2', 'g1', 'i-OXI-4'] } : { items: [] }));
  paletteSearch.opened();
  await settle();
  const { viewed } = paletteSearch.sections('');
  expect(viewed.map((s) => [s.group, s.items.map((i) => i.command.title)])).toEqual([['Recently viewed', ['Backups', 'Backup fails']]]);
  expect(paletteSearch.sections('x').viewed).toEqual([]);
});

it('forgets everything when someone signs out', async () => {
  await type('backup');
  under('issues')[0].answer(hits);
  await settle();
  forgetPerson();
  under('pages')[0].answer(pages);
  await settle();
  expect(groups('backup')).toEqual([]);
});
