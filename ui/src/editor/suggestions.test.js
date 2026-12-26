// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { flushSync } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn() } }));

const { api } = await import('../lib/api.js');
const { renderMarkdown } = await import('../lib/markdown.js');
const { nav } = await import('../state/nav.svelte.js');
const { projects } = await import('../state/projects.svelte.js');
const { Suggest } = await import('./suggest.svelte.js');
const { markdownOf, putIn } = await import('./suggestions.js');

const status = { name: 'Open', category: 'todo' };
const issue = (key, summary = 'Rotate') => ({ id: `id-${key}`, key, summary, status });
const page = (short_id, title) => ({ id: `id-${short_id}`, short_id, title, path: `/x-${short_id}`, project: { name: 'Ops' }, space: null, ancestors: [] });
const asked = () => api.get.mock.calls.map(([p]) => decodeURIComponent(p));
let answers;
let picked;
let suggest;
beforeEach(() => {
  vi.useFakeTimers();
  projects.items = [{ id: 'p', key: 'OXI' }];
  answers = {
    '/search/recent': { items: [issue('OXI-7')], pages: [page('aaaa2222', 'Notes')], order: ['id-aaaa2222', 'id-OXI-7'] },
    '/search?': { issues: [{ issue: issue('OXI-3'), matched: 'summary', score: 1 }], projects: [], pages: [{ page: page('k7m2qx9a', 'Install guide'), matched: 'title', snippet: null, score: 1 }] },
    '/references': { issues: [issue('OXI-12'), issue('OXI-120')], pages: [] },
    mentionable: [{ id: 'u', username: 'ada', display_name: 'Ada' }],
  };
  api.get.mockImplementation(async (path) => Object.entries(answers).find(([part]) => path.includes(part))[1]);
  picked = [];
  suggest = new Suggest({ id: 's', project: () => 'OXI', onpick: (what, at) => picked.push([what, at]) });
});
afterEach(() => {
  suggest.close();
  vi.clearAllMocks();
  vi.useRealTimers();
});
const pass = async (ms = 200) => (await vi.advanceTimersByTimeAsync(ms), flushSync());
const type = async (text) => (suggest.check(text), await pass());
const press = (key) => {
  const e = new KeyboardEvent('keydown', { key, cancelable: true });
  return [suggest.key(e), e.defaultPrevented];
};
const listed = () => suggest.items.map((i) => i.user?.username ?? i.page?.title ?? i.issue.key);

it('Enter never picks from the answer to other letters', async () => {
  await type('see [[install g');
  const late = Promise.withResolvers();
  api.get.mockReturnValueOnce(late.promise);
  await type('see [[install gu');
  suggest.check('see [[install guid');
  expect(press('Enter')).toEqual([true, true]);
  late.resolve({ issues: [], projects: [], pages: [{ page: page('bbbb2222', 'Gum'), matched: 'title', snippet: null, score: 1 }] });
  await pass(50);
  expect(picked).toEqual([]);
  await pass();
  expect(picked.map(([what]) => what.text)).toEqual(['Install guide']);
});

describe('pages after [[', () => {
  it('starts with what you had open last', async () => {
    await type('see [[');
    expect(listed()).toEqual(['Notes', 'OXI-7']);
    await type('see [[n');
    expect(listed()).toEqual(['Notes']);
    expect(asked()).toEqual(['/search/recent?limit=20']);
  });
  it('finds pages, then issues, and links to the page', async () => {
    await type('see [[install g');
    expect(asked()).toEqual(['/search?q=install g&limit=8&kinds=pages,issues']);
    expect(listed()).toEqual(['Install guide', 'OXI-3']);
    expect(press('Enter')).toEqual([true, true]);
    expect(picked).toEqual([[{ text: 'Install guide', href: '/p/k7m2qx9a' }, { start: 4, length: 11 }]]);
    expect(suggest.open).toBe(false);
  });
  it('writes the key of an issue', async () => {
    await type('[[rotate');
    press('ArrowUp');
    press('Tab');
    expect(picked[0][0]).toEqual({ text: 'OXI-3' });
  });
  it.each(['if [[ -f x', '[[a]] b', '[[a\nb', `[[${'x'.repeat(61)}`, '[a'])('not in %j', async (text) => {
    await type(text);
    expect(api.get).not.toHaveBeenCalled();
    expect(suggest.current).toBeNull();
  });
  it('says when there is none', async () => {
    answers['/search?'] = { issues: [], pages: [] };
    await type('[[nowhere');
    expect(suggest.says).toBe('No page or issue by that name');
  });
  it('has the page you are on last, where it was the first you had open', async () => {
    nav.path = '/projects/OPS/pages/notes-aaaa2222';
    await type('see [[');
    expect(listed()).toEqual(['OXI-7', 'Notes']);
    nav.path = '/';
  });
  it.each(['[[', '[[slow'])('says that it is looking when that takes a while, and Enter waits for it (%s)', async (text) => {
    const late = Promise.withResolvers();
    api.get.mockReturnValueOnce(late.promise);
    suggest.check(text);
    await pass(150);
    expect(suggest.says).toBe('');
    await pass(400);
    expect(suggest.says).toBe('Looking…');
    expect(press('Enter')).toEqual([true, true]);
    late.resolve(text === '[[' ? answers['/search/recent'] : answers['/search?']);
    await pass();
    expect(picked).toHaveLength(1);
    expect(suggest.says).toBe('');
  });
  it('Escape ends the looking, and only that', async () => {
    api.get.mockReturnValueOnce(new Promise(() => {}));
    await type('[[slow');
    expect(press('Escape')).toEqual([true, true]);
    expect(suggest.current).toBeNull();
    expect(press('Escape')).toEqual([false, false]);
  });
  it('says when it could not look, and then Enter is an Enter', async () => {
    api.get.mockRejectedValueOnce(new Error('offline'));
    await type('[[slow');
    expect(suggest.says).toBe('The search didn’t work');
    expect(press('Enter')).toEqual([false, false]);
  });
  it('Enter is an Enter when nothing fits', async () => {
    answers['/search?'] = { issues: [], pages: [] };
    await type('[[nowhere');
    expect(press('Enter')).toEqual([false, false]);
  });
});

describe('issues while a key is typed', () => {
  it('those you know at first, then every one that starts like it', async () => {
    await type('fix OXI-');
    expect(listed()).toEqual(['OXI-7']);
    await type('fix OXI-1');
    expect(listed()).toEqual(['OXI-12', 'OXI-120']);
    const numbers = asked().at(-1).split('=')[1].split(',');
    expect(numbers).toHaveLength(100);
    expect(numbers).toEqual(expect.arrayContaining(['OXI-1', 'OXI-10', 'OXI-19', 'OXI-100', 'OXI-188']));
  });
  it('leave Enter alone while a number may be all of it, until one is marked', async () => {
    await type('fix OXI-12');
    expect(listed()).toEqual(['OXI-120']);
    expect(suggest.aria['aria-activedescendant']).toBeUndefined();
    expect(press('Enter')).toEqual([false, false]);
    expect(suggest.open).toBe(false);
    await type('fix OXI-1');
    press('ArrowDown');
    press('ArrowDown');
    press('Tab');
    expect(picked[0][0]).toEqual({ text: 'OXI-120' });
  });
  it('take it after the dash, like people and pages', async () => {
    await type('fix OXI-');
    press('Enter');
    expect(picked[0][0]).toEqual({ text: 'OXI-7' });
  });
  it('do not take an Enter that came before the answer', async () => {
    await type('fix OXI-1');
    suggest.check('fix OXI-12');
    expect(press('Enter')).toEqual([false, false]);
    await pass();
    expect(picked).toEqual([]);
  });
  it.each(['UTF-8', 'xOXI-1', '/OXI-1', 'oxi-1'])('not for %j', async (text) => {
    await type(text);
    expect(suggest.current).toBeNull();
  });
});

// The list has the arrow keys and Enter: it may not open while someone only reads or moves about.
describe('opens for what is typed, and only that', () => {
  /** `|` is the caret. */
  const see = async (text, how) => {
    const [before, after] = text.split('|');
    suggest.check(before, how, { at: before.length, after });
    await pass();
    return suggest.open;
  };
  it.each(['caret', 'change', 'delete'])('not for a %s that ends at a word', async (how) => {
    await see('Ask @ada now|', 'caret');
    expect(await see('Ask @ada| now', how)).toBe(false);
    expect(press('Enter')).toEqual([false, false]);
    expect(press('ArrowUp')).toEqual([false, false]);
    expect(api.get).not.toHaveBeenCalled();
  });
  it('closes when the caret leaves the word, or moves in it, and stays closed on the way back', async () => {
    for (const to of ['Ask| @a', 'Ask @|a']) {
      expect(await see('Ask @a|', 'insert')).toBe(true);
      expect(await see(to, 'caret')).toBe(false);
      expect(await see('Ask @a|', 'caret')).toBe(false);
      await see('|', 'caret');
    }
  });
  it('stays for a key that moved nothing', async () => {
    await see('Ask @a|', 'insert');
    expect(await see('Ask @a|', 'caret')).toBe(true);
  });
  it('opens again for the next letter, at the end of the word', async () => {
    await see('Ask @a|', 'caret');
    expect(await see('Ask @ad|', 'insert')).toBe(true);
  });
  it('not in the middle of a word that was there', async () => {
    await see('Ask @a|da', 'caret');
    expect(await see('Ask @ax|da', 'insert')).toBe(false);
  });
  it('for letters taken back in the word, but not for a space taken back after it', async () => {
    await see('Ask @adx|', 'caret');
    expect(await see('Ask @ad|', 'delete')).toBe(true);
    await see('Ask @ad now|', 'caret');
    await see('Ask @ad |', 'delete');
    expect(await see('Ask @ad|', 'delete')).toBe(false);
  });
  it('follows undo and a paste while it is open, and closes when they lead elsewhere', async () => {
    await see('Ask @a|', 'insert');
    expect(await see('Ask @ad|', 'change')).toBe(true);
    expect(await see('Ask @ad and @a|', 'change')).toBe(false);
  });
  it('not for a new line or list before the same words', async () => {
    await see('@ada|', 'caret');
    suggest.check('@ada', 'insert', { at: 12 });
    await pass();
    expect(suggest.open).toBe(false);
  });
});

describe('the keys', () => {
  it('belong to the input method while a word is composed', async () => {
    await type('[[');
    const e = new KeyboardEvent('keydown', { key: 'Enter', cancelable: true, isComposing: true });
    expect(suggest.key(e)).toBe(false);
    expect(e.defaultPrevented).toBe(false);
    expect(picked).toEqual([]);
  });
  it('and so does the Enter that ended it, which WebKit sends after the composition', async () => {
    await type('[[');
    const e = new KeyboardEvent('keydown', { key: 'Enter', keyCode: 229, cancelable: true });
    expect(suggest.key(e)).toBe(false);
    expect(picked).toEqual([]);
  });
  it('Enter before the answer waits for it, and takes the best for all you typed', async () => {
    await type('[[');
    suggest.check('[[inst');
    expect(press('Enter')).toEqual([true, true]);
    expect(picked).toEqual([]);
    await pass();
    expect(picked[0][0].text).toBe('Install guide');
  });
  it('and forgets it if you type on', async () => {
    await type('[[');
    suggest.check('[[inst');
    press('Enter');
    await type('[[insta');
    expect(picked).toEqual([]);
    expect(suggest.open).toBe(true);
  });
  it('Escape closes it for this one, and not for the next', async () => {
    await type('a [[in');
    press('Escape');
    await type('a [[ins');
    expect(suggest.current).toBeNull();
    await type('a [[ins ]] b [[in');
    expect(suggest.open).toBe(true);
  });
  it('one search at a time, and the newest waits', async () => {
    const first = Promise.withResolvers();
    api.get.mockReturnValueOnce(first.promise);
    for (const q of ['[[in', '[[ins', '[[inst']) await type(q);
    expect(asked()).toHaveLength(1);
    first.resolve({ issues: [], pages: [{ page: page('zzzz2222', 'Old') }] });
    await pass();
    expect(asked().map((p) => /q=(\w+)/.exec(p)[1])).toEqual(['in', 'inst']);
    expect(listed()).toEqual(['Install guide', 'OXI-3']);
  });
});

describe('what is written', () => {
  it.each(['Plain', 'a [b] (c)', '**x** _y_ `z`', '<b>x</b> &amp;', 'back\\slash', '@ada \u202Ex', 'a | b', '![x](y)', '~~x~~'])('is a link with the title as text: %j', (title) => {
    const box = document.createElement('div');
    box.innerHTML = renderMarkdown(markdownOf({ text: title, href: '/p/k7m2qx9a' }), { mentions: (name) => ({ username: name }) });
    const a = box.querySelector('a');
    expect(a.getAttribute('href')).toBe('/p/k7m2qx9a');
    expect(a.textContent).toBe(title.replace('\u202E', ''));
    expect(a.querySelector('*')).toBeNull();
  });
  it.each([
    ['hi @ad', '@ada', 'hi @ada ', 8],
    ['Thanks @ad|?', '@ada', 'Thanks @ada?', 11],
    ['Ping @ad| now', '@ada', 'Ping @ada now', 10],
    ['Ping @ad|, please', '@ada', 'Ping @ada, please', 9],
  ])('%j with a space after it where one is missing', (text, put, value, caret) => {
    const [before, after = ''] = text.split('|');
    expect(putIn(before + after, before.indexOf('@'), before.length, put)).toEqual({ value, caret });
  });
});
