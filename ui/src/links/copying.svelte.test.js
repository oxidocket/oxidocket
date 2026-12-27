// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fakeLayout } from '../editor/testing.js';
vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn() } }));

const { api } = await import('../lib/api.js');
const { forgetPerson } = await import('../lib/forget.js');
const { chipsIn } = await import('../lib/referenceChips.js');
const { noteFiles, refsKnown } = await import('../state/references.svelte.js');
const { mountRich } = await import('../editor/rich.js');
const { cleanPasted } = await import('../editor/pastedHtml.js');
const { default: Markdown } = await import('../issues/Markdown.svelte');

const issue = { id: 'i4', key: 'OXI-4', summary: 'Rotate the keys', status: { name: 'To Do', category: 'todo' } };
const card = { id: 'p1', short_id: 'k7m2qx9a', title: 'Install guide', path: '/p/k7m2qx9a', project: { id: 'x', key: 'OPS', name: 'Secret place' }, space: null, ancestors: [] };
const at = `${location.origin}/p/k7m2qx9a`;
let app;
let rich;
beforeEach(() => {
  fakeLayout();
  api.get.mockResolvedValue({ issues: [issue], pages: [card] });
});
afterEach(async () => {
  rich?.destroy();
  rich = null;
  await unmount(app);
  document.body.replaceChildren();
  forgetPerson();
});
const box = () => document.querySelector('.markdown');
async function show(source) {
  app = mount(Markdown, { target: document.body, props: { source } });
  // Until all that it refers to has been looked up, and shows.
  await vi.waitFor(() => (flushSync(), expect(refsKnown(chipsIn(box()))).toBe(true)));
  flushSync();
}
/** Copy a range, by default everything. Returns what the clipboard has, if it was not left to the browser. */
function copy(range = (() => { const r = document.createRange(); r.selectNodeContents(box()); return r; })(), from = box()) {
  getSelection().removeAllRanges();
  getSelection().addRange(range);
  const data = {};
  const e = new Event('copy', { bubbles: true, cancelable: true });
  Object.assign(e, { clipboardData: { setData: (type, text) => (data[type] = text) } });
  from.dispatchEvent(e);
  return e.defaultPrevented ? data : null;
}
async function paste(html) {
  rich = await mountRich({ root: document.body.appendChild(document.createElement('div')), value: '', attributes: () => ({}), remoteImages: () => false, lookup: () => null, onkey: () => false, onselect: () => {}, onchange: () => {} });
  rich.view.pasteHTML(html);
  return rich.getMarkdown().trim();
}

const CONTENT = '/api/v1/attachments/0197f0a2-0000-4abc-8def-000000000001/content';

describe('what is copied from a text and pasted into another is what was written', () => {
  it.each([
    'Fix OXI-4 as in [**the** guide](/p/k7m2qx9a "Read it") today',
    `See ${at} now`,
    at,
    '- one OXI-4\n- two\n- three',
    '| a | b |\n| --- | --- |\n| OXI-4 | [x](/p/k7m2qx9a) |',
    `Fix OXI-4\n\n![A pump](${CONTENT})\n\ntoday`,
  ])('%s', async (source) => {
    await show(source);
    const data = copy();
    const same = (text) => text.replaceAll(':-', '---');
    expect(same(await paste(data['text/html']))).toBe(source);
    rich.destroy();
    // As the browser would copy it.
    expect(same(await paste(box().innerHTML))).toBe(source);
  });
  // The layout stays behind, but no word and no file does.
  it.each([
    [':::figure{align=right width=50}\n![A pump](URL)\nThe *old* one\n:::', '![A pump](URL)\n\nThe *old* one'],
    ['::file[report.pdf]{ref=0197f0a2-0000-4abc-8def-000000000001 view=preview}', '[report.pdf](URL)'],
    ['::::columns\n:::column\nLeft\n:::\n:::column\nRight OXI-4\n:::\n::::', 'Left\n\nRight OXI-4'],
  ])('%s', async (source, plain) => {
    const all = (text) => `Fix OXI-4\n\n${text.replaceAll('URL', CONTENT)}\n\ntoday`;
    await show(all(source));
    expect(await paste(copy()['text/html'])).toBe(all(plain));
    rich.destroy();
    expect(await paste(box().innerHTML)).toBe(all(plain));
  });
  it('without the size and the preview of a file', async () => {
    api.get.mockResolvedValue({ size_bytes: 51_200, state: 'failed', reason: 'timeout' });
    await show(`Before\n\n::file[report.pdf]{ref=0197f0a2-0000-4abc-8def-000000000001 view=preview}\n\nafter`);
    await vi.waitFor(() => expect(box().querySelector('.md-file-size')).toBeTruthy());
    expect(box().querySelector('.md-file-view').textContent).toContain('No preview');
    const written = `Before\n\n[report.pdf](${CONTENT})\n\nafter`;
    const data = copy();
    expect(data['text/plain']).toBe('Before\n\nreport.pdf\n\nafter');
    expect(await paste(data['text/html'])).toBe(written);
    rich.destroy();
    expect(await paste(box().innerHTML)).toBe(written);
  });  it('part of a list or of a table stays one', async () => {
    await show('- one OXI-4\n- two\n- three');
    const range = document.createRange();
    const [first, second] = box().querySelectorAll('li');
    range.setStart(first.firstChild, 0);
    range.setEnd(second.firstChild, 3);
    expect(await paste(copy(range)['text/html'])).toBe('- one OXI-4\n- two');
  });
  it('a chip that was selected by itself is the key', async () => {
    await show('Fix OXI-4 today');
    const range = document.createRange();
    range.selectNodeContents(box().querySelector('.ref'));
    expect(copy(range)).toEqual({ 'text/html': 'OXI-4', 'text/plain': 'OXI-4' });
  });
  it('a word of the title in it is that word', async () => {
    await show('Fix OXI-4 today');
    const range = document.createRange();
    const title = box().querySelector('.ref-title').firstChild;
    range.setStart(title, 0);
    range.setEnd(title, 6);
    expect(copy(range)).toEqual({ 'text/html': 'Rotate', 'text/plain': 'Rotate' });
  });
});

it('other programs get the words, and addresses that work there', async () => {
  await show('Fix OXI-4 as in [the guide](/p/k7m2qx9a)\nsoon\n\n- a\n- b\n\n```\nx = 1\n  y\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |');
  // What the screen adds to a text is not part of it.
  box().querySelector('td').append(Object.assign(document.createElement('button'), { textContent: 'Sort' }));
  const data = copy();
  expect(data['text/plain']).toBe('Fix OXI-4 as in the guide\nsoon\n\na\nb\n\nx = 1\n  y\n\na\tb\n1\t2');
  expect(data['text/html']).toContain(`<a href="${at}"`);
  expect(data['text/html']).not.toMatch(/Secret place|Rotate|To Do|data-|svg|button/);
});
it('leaves to the browser what has no chips, and what is copied from a field', async () => {
  await show('Nothing here');
  expect(copy()).toBeNull();
  await unmount(app);
  document.body.replaceChildren();
  await show('OXI-4');
  expect(copy(undefined, document.body.appendChild(document.createElement('textarea')))).toBeNull();
});

describe('pasted HTML', () => {
  it.each([
    ['our address', `<a href="${at}">the guide</a>`, '<a href="/p/k7m2qx9a">the guide</a>'],
    ['our address with more', `<a href="${location.origin}/projects?a=1&amp;b#c">x</a>`, '<a href="/projects?a=1&amp;b#c">x</a>'],
    ['another site', '<a href="https://x.example/p/k7m2qx9a">x</a>', null],
    ['an address that is all there is to read', `<a href="${at}">${at}</a>`, null],
    ['one that would lead elsewhere without its site', `<a href="${location.origin}//evil.example/x">x</a>`, null],
    ['one with a name in it', `<a href="${location.origin.replace('//', '//good@')}/p/k7m2qx9a">x</a>`, null],
    ['what is no address at all', '<a href="http://[x">x</a>', null],
    ['no address', '<a name="x">x</a>', null],
    ['what is no key', '<a data-issue="Pay up">OXI-4</a>', null],
    ['an address that is another', '<a href="https://x.example" data-leads="k7m2qx9a" data-written="/p/k7m2qx9a">x</a>', '<a href="https://x.example">x</a>'],
  ])('%s', (_, html, clean) => {
    expect(cleanPasted(`<p>${html}</p>`)).toBe(`<p>${clean ?? html}</p>`);
  });
});

it('copies what was written about a file that is not there', async () => {
  const url = '/api/v1/attachments/0197f0a2-2222-4abc-8def-0123456789ab/content';
  noteFiles({ attachments: [{ id: '0197f0a2-2222-4abc-8def-0123456789ab', available: false }] });
  await show(`See ![sketch](${url}) and [the report](${url}).`);
  expect(box().textContent).toContain('(not available)');
  expect(copy()['text/plain']).toBe('See sketch and the report.');
});
