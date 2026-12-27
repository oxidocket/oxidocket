// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

import { flushSync } from 'svelte';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import vectors from '../../../crates/oxidocket/tests/fixtures/markdown_blocks.json';
import { TextSelection } from '@milkdown/prose/state';
import { expectLinear } from '../lib/testing.js';
import { fakeLayout } from './testing.js';
vi.mock('../lib/api.js', async (original) => ({ ...(await original()), api: { get: vi.fn() } }));

const { api } = await import('../lib/api.js');
const { forgetPerson } = await import('../lib/forget.js');
const { refsHeard } = await import('../state/references.svelte.js');
const { mountRich } = await import('./rich.js');

let issues;
let title;
beforeEach(() => {
  fakeLayout();
  issues = (key) => ({ id: key, key, summary: 'Rotate the keys', status: { name: 'Done', category: 'done' } });
  title = 'Install guide';
  api.get.mockImplementation(async (path) => {
    const q = new URL(path, 'http://x').searchParams;
    const list = (name) => q.get(name)?.split(',') ?? [];
    return {
      issues: list('issues').map(issues).filter(Boolean),
      pages: list('pages').map((id) => ({ id: `id-${id}`, short_id: id, title, project: { name: 'Operations' }, space: null, ancestors: [] })),
    };
  });
});
const open = [];
async function mount(value) {
  const root = document.body.appendChild(document.createElement('div'));
  root.className = 'rich';
  const onchange = vi.fn();
  const rich = await mountRich({ root, value, attributes: () => ({ class: 'markdown' }), remoteImages: () => false, lookup: () => null, onkey: () => false, onselect: () => {}, onchange });
  open.push(rich);
  return { rich, root, onchange };
}
afterEach(() => {
  while (open.length) open.pop().destroy();
  document.body.replaceChildren();
  forgetPerson();
  vi.clearAllMocks();
});
const settle = async (ms = 80) => {
  flushSync();
  await new Promise((done) => setTimeout(done, ms));
  flushSync();
};
const now = (root) => [...root.querySelectorAll('.ref-now')].map((n) => n.textContent.trim());

describe('the Markdown never knows of the chips', () => {
  it.each(vectors.cases.map((c) => [c.name, c.markdown]))('%s', async (_, markdown) => {
    const { rich, onchange } = await mount(markdown);
    await settle();
    expect(rich.getMarkdown()).toBe(markdown);
    expect(onchange).not.toHaveBeenCalled();
  });
  it('nor when something is typed beside them', async () => {
    const { rich, root } = await mount('See OXI-4 and [the guide](/p/k7m2qx9a)');
    await settle();
    expect(now(root)).toHaveLength(1);
    rich.focus('end');
    rich.insertText(' today');
    expect(rich.getMarkdown()).toBe('See OXI-4 and [the guide](/p/k7m2qx9a) today');
  });
});

it('says nothing beside an address to a part of a page, or beside one you are writing', async () => {
  const { rich, root } = await mount(`${location.origin}/p/k7m2qx9a#setup\n\n<${location.origin}/p/k7m2qx9b>`);
  await settle();
  expect(now(root)).toEqual(['Install guide']);
  const { view } = rich;
  view.dispatch(view.state.tr.insertText('s', view.state.doc.content.size - 3));
  view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, view.state.doc.content.size - 3)).insertText('t'));
  await settle();
  expect(now(root)).toEqual([]);
});
it('shows the title of a page beside a bare address that stands alone, but not in headings and cells', async () => {
  const at = `${location.origin}/p/k7m2qx9a`;
  const { rich, root } = await mount(`${at}\n\n- <${at}>\n  - more\n\n## ${at}\n\n| a |\n|---|\n| ${at} |\n\nSee ${at}\n\n**The vendor is** <${at}>\n\n${at}.\n\n![x](/i.png) ${at}`);
  await settle();
  expect(now(root)).toEqual(['Install guide', 'Install guide']);
  expect(root.querySelector('td').textContent).toBe(at);
  expect(rich.getMarkdown()).toContain(`- <${at}>`);
});
it('waits with an address that is being written until you leave it', async () => {
  const { rich, root } = await mount('');
  rich.focus('end');
  rich.insertText(`${location.origin}/p/k7m2qx9a`);
  await settle();
  expect(root.querySelector('.ref-icon')).not.toBeNull();
  expect(now(root)).toEqual([]);
  rich.insertText(' ');
  await settle();
  expect(now(root)).toEqual(['Install guide']);
});
it('says how to open every link, and opens it', async () => {
  const opened = vi.spyOn(window, 'open').mockReturnValue(null);
  const { root } = await mount('[a](https://a.example/ "Read *this*") https://b.example, www.c.example ada@d.example [**bold** e](/p/k7m2qx9a "Mine")');
  await settle();
  const said = (text) => [...root.querySelectorAll('[title]')].filter((n) => n.textContent.includes(text)).at(-1).title;
  expect(said('a')).toContain('Ctrl+click to open');
  expect(['https://b', 'www.c', 'ada@d'].map(said)).toEqual(Array(3).fill('Ctrl+click to open'));
  expect(root.querySelector('a').querySelector('[title]').title).toBe('Read *this*\nCtrl+click to open');
  expect(said('bold')).toBe('Mine\nInstall guide (Operations)\nCtrl+click to open');
  expect([...root.querySelectorAll('.bare-link')].map((n) => n.dataset.address)).toEqual(['https://b.example', 'www.c.example', 'ada@d.example']);
  const { view } = open.at(-1);
  const click = (target, keys) => view.someProp('handleClick', (f) => f(view, 1, { target, ...keys })) ?? false;
  const bare = [...root.querySelectorAll('.bare-link')];
  expect(bare.map((n) => click(n, {}))).toEqual([false, false, false]);
  expect(opened).not.toHaveBeenCalled();
  expect([click(bare[0], { metaKey: true }), click(bare[1], { ctrlKey: true }), click(bare[2], { metaKey: true })]).toEqual([true, true, true]);
  click(root.querySelector('a').firstChild, { ctrlKey: true });
  expect(opened.mock.calls.map(([to]) => to)).toEqual(['https://b.example/', 'https://www.c.example/', 'mailto:ada@d.example', 'https://a.example/']);
  opened.mockRestore();
});
it('shows what the address of an issue leads to, as readers see it', async () => {
  const { root } = await mount('http://localhost:3000/issues/OXI-4\n\nSee http://localhost:3000/issues/OXI-5 and [the keys](/issues/OXI-6)');
  await settle();
  expect(now(root)).toEqual(['OXI-4 Rotate the keys Done']);
  expect([...root.querySelectorAll('.ref-issue[title]')].map((a) => a.title.split('\n')[0])).toEqual(['OXI-4', 'OXI-5', 'OXI-6'].map((key) => `${key} Rotate the keys (Done)`));
});
it('gives links with words of their own one look, whatever they lead to, as readers see them', async () => {
  const { root } = await mount('[the keys](/issues/OXI-4), [the guide](/p/k7m2qx9a), [**bold** `x`](/issues/OXI-4#comment-7)');
  await settle();
  const looks = [...root.querySelectorAll('a > [title], a [title]')].map((n) => [n.textContent, n.matches('.ref.ref-title')]);
  expect(looks.length).toBeGreaterThanOrEqual(3);
  expect(looks.filter(([, same]) => !same)).toEqual([]);
  // Only a page has an icon.
  expect(root.querySelectorAll('.ref-icon svg')).toHaveLength(1);
});
it('takes an address to a part of an issue or a page for a link, and asks for nothing', async () => {
  const { root } = await mount(`${location.origin}/issues/OXI-4#comment-7 ${location.origin}/p/k7m2qx9a#setup`);
  await settle();
  expect(api.get).not.toHaveBeenCalled();
  expect(root.querySelector('.ref')).toBeNull();
  const opened = vi.spyOn(window, 'open').mockReturnValue(null);
  const { view } = open.at(-1);
  for (const target of root.querySelectorAll('.bare-link')) view.someProp('handleClick', (f) => f(view, 1, { target, metaKey: true }));
  expect(opened.mock.calls.map(([to]) => to)).toEqual([`${location.origin}/issues/OXI-4#comment-7`, `${location.origin}/p/k7m2qx9a#setup`]);
  opened.mockRestore();
});
it('sees no issue in an address, as readers', async () => {
  const { root } = await mount('https://x.example/OXI-4');
  await settle();
  expect(root.querySelector('.ref')).toBeNull();
});
it('shows title and status after a key, and beside a link only its own words', async () => {
  const { root } = await mount('OXI-4, [the guide](/p/k7m2qx9a), [Install guide](/p/k7m2qx9b)\n\n## OXI-5\n\n`OXI-6` [OXI-7](https://x.io)\n\n```\nOXI-8\n```\n\n| a |\n|---|\n| OXI-5 |');
  await settle();
  expect(api.get.mock.calls.map(([p]) => decodeURIComponent(p))).toEqual(['/references?issues=OXI-4,OXI-5&pages=k7m2qx9a,k7m2qx9b']);
  expect(now(root)).toEqual(['Rotate the keys Done']);
  expect(root.querySelector('.ref-page').title).toBe('Install guide (Operations)\nCtrl+click to open');
  expect(root.querySelectorAll('.ref-icon')).toHaveLength(2);
  expect(root.querySelector('td').textContent).toBe('OXI-5');
  expect(root.querySelector('h2 .ref-issue').title).toBe('OXI-5 Rotate the keys (Done)');
});
it('reads a link with bold words as one', async () => {
  title = 'Big guide';
  const { root } = await mount('[Big **guide**](/p/k7m2qx9a)');
  await settle();
  expect(root.querySelectorAll('.ref-icon')).toHaveLength(1);
  expect(now(root)).toEqual([]);
});
it('leaves what is not there for you as it is', async () => {
  issues = () => null;
  const { root } = await mount('See OXI-4');
  await settle();
  expect(root.querySelector('.ref')).toBeNull();
});
it('waits with a key that is being written until you leave it', async () => {
  const { rich, root } = await mount('');
  rich.focus('end');
  rich.insertText('See OXI-4');
  await settle();
  expect(root.querySelector('.ref-key').textContent).toBe('OXI-4');
  expect(now(root)).toEqual([]);
  rich.insertText(' ');
  await settle();
  expect(now(root)).toEqual(['Rotate the keys Done']);
  // Back at it to look, nothing moves.
  const { view } = rich;
  view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, 7)));
  expect(now(root)).toEqual(['Rotate the keys Done']);
});
it('follows changes', async () => {
  const { root } = await mount('OXI-4');
  await settle();
  issues = (key) => ({ id: key, key, summary: '<b>New</b>', status: { name: 'Open', category: 'todo' } });
  refsHeard({ kind: 'issue.updated', data: { key: 'OXI-4' } });
  await settle(480);
  expect(now(root)).toEqual(['<b>New</b> Open']);
  expect(root.querySelector('b')).toBeNull();
});
it('takes time in proportion to the text', async () => {
  const { rich } = await mount('');
  await expectLinear((n) => 'See OXI-4 and [a](/p/k7m2qx9a).\n\n'.repeat(n), (text) => rich.setMarkdown(text), 40);
});
