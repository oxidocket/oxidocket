// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

import { afterEach, describe, expect, it, vi } from 'vitest';
import vectors from '../../../crates/oxidocket/tests/fixtures/markdown_blocks.json';
import { mountRich } from './rich.js';
import { fakeLayout } from './testing.js';

fakeLayout();

const TEXTS = {
  empty: '',
  prose: 'Some *text* with _both_ kinds of **strong** and __strong__, `code`, ~~gone~~.\n',
  'no final newline': 'One line',
  'extra blank lines': 'One\n\n\n\nTwo\n\n\n',
  'Windows line ends': 'One\r\n\r\n- a\r\n- b\r\n',
  names: 'Mail ada@example.com, not \\@ada, about foo_bar and snake_case_name to @grace.\n',
  bullets: '* a\n* b\n    * deep\n\n+ c\n\n1) one\n2) two\n\n- [ ] open\n- [x] done\n',
  code: 'Run:\n\n~~~js title="x"\nconst a = 1; // @ada \\@b\n~~~\n\n    indented\n',
  table: '| a | b |\n|---|:-:|\n| 1 | x \\| y |\n',
  html: 'A <b>bold</b> <script>alert(1)</script>\n\n<div onclick="x()">block</div>\n',
  links: '[a](https://example.com "T") [b][ref] <https://example.org> https://example.net\n\n[ref]: https://example.com/ref\n',
  breaks: 'one  \ntwo\\\nthree\nfour\n',
  headings: 'Title\n=====\n\n## Two ##\n\n***\n\n> quote\n> more\n',
  entities: 'AT&amp;T &copy; 5 * 3 < 4\n',
};
for (const v of vectors.cases) TEXTS[`block: ${v.name}`] = v.markdown;

const open = [];
async function mount(value, options = {}) {
  const root = document.body.appendChild(document.createElement('div'));
  const onchange = vi.fn();
  const rich = await mountRich({
    root,
    value,
    attributes: () => ({}),
    remoteImages: () => false,
    lookup: () => null,
    onkey: () => false,
    onselect: () => {},
    onchange,
    ...options,
  });
  open.push(rich);
  return { rich, root, onchange };
}
afterEach(() => {
  while (open.length) open.pop().destroy();
  document.body.replaceChildren();
});

describe('text nobody touched', () => {
  it.each(Object.entries(TEXTS))('stays byte for byte: %s', async (_, text) => {
    const { rich, onchange } = await mount(text);
    expect(rich.getMarkdown()).toBe(text);
    expect(onchange).not.toHaveBeenCalled();
  });

  it.each(Object.entries(TEXTS).filter(([, t]) => t && !t.includes('\r')))('stays beside an edit: %s', async (_, text) => {
    const { rich } = await mount(`${text.trimEnd()}\n\nLast words\n`);
    rich.focus();
    rich.insertText('!');
    const out = rich.getMarkdown();
    expect(out.startsWith(text.trimEnd())).toBe(true);
    expect(out.trimEnd().endsWith('Last words!')).toBe(true);
  });

  it('is replaced from outside without a trace', async () => {
    const { rich } = await mount('draft');
    rich.focus();
    rich.insertText(' more');
    rich.setMarkdown('* other\n');
    expect(rich.getMarkdown()).toBe('* other\n');
  });
});

describe('what is typed', () => {
  it('keeps email addresses and names as they are, so they are found', async () => {
    const { rich } = await mount('');
    rich.insertText('ask ada@example.com or @grace about foo_bar');
    expect(rich.getMarkdown().trim()).toBe('ask ada@example.com or @grace about foo_bar');
  });
  /** Type character by character, as the browser reports it, so input rules run. */
  const type = ({ view }, text) => {
    for (const char of text) {
      const { from, to } = view.state.selection;
      if (!view.someProp('handleTextInput', (f) => f(view, from, to, char, () => view.state.tr.insertText(char, from, to)))) view.dispatch(view.state.tr.insertText(char, from, to));
    }
  };
  it.each([
    ['**bold** x', '**bold** x'],
    ['`code` x', '`code` x'],
    ['## Head', '## Head'],
    ['- item', '- item'],
    ['[ ] todo', '- [ ] todo'],
    ['[x] done', '- [x] done'],
    ['\\@ada', '\\@ada'],
  ])('reads Markdown as it is typed: %s', async (typed, text) => {
    const { rich } = await mount('');
    type(rich, typed);
    expect(rich.getMarkdown().trim()).toBe(text);
  });
  it('writes no character codes for spaces at the edges of a line', async () => {
    const { rich } = await mount('');
    type(rich, 'word ');
    expect(rich.getMarkdown()).not.toContain('&#');
    rich.insertText('\n lead');
    expect(rich.getMarkdown()).not.toContain('&#');
    type(rich, ' ');
    rich.view.dispatch(rich.view.state.tr.replaceSelectionWith(rich.view.state.schema.nodes.hardbreak.create({ isInline: true })));
    type(rich, ' x');
    expect(rich.getMarkdown()).not.toContain('&#');
    type(rich, ' **b** ');
    expect(rich.getMarkdown()).not.toContain('&#');
    rich.run('bold');
    rich.insertText('strong ');
    rich.run('bold');
    rich.insertText('plain');
    expect(rich.getMarkdown()).not.toContain('&#');
    expect(rich.getMarkdown()).toContain('**strong** plain');
    const head = await mount('');
    type(head.rich, '# Head ');
    expect(head.rich.getMarkdown().trim()).toBe('# Head');
  });
  it('writes an address that links to itself as people type it', async () => {
    const pasted = await mount('');
    pasted.rich.view.pasteHTML('<p><a href="mailto:ada@example.com">ada@example.com</a> <a href="https://example.com/a">https://example.com/a</a></p>');
    expect(pasted.rich.getMarkdown()).not.toMatch(/<|\\@/);
    for (const href of ['mailto:ada@example.com', 'https://example.com']) {
      const { rich } = await mount('');
      rich.setLink(href);
      expect(rich.getMarkdown()).not.toMatch(/<|\\@/);
    }
  });
  it('keeps Windows line ends beside an edit', async () => {
    const { rich } = await mount('One\r\n\r\n* a\r\n* b\r\n\r\nLast\r\n');
    rich.focus();
    rich.insertText('!');
    expect(rich.getMarkdown()).toBe('One\r\n\r\n* a\r\n* b\r\n\r\nLast!\r\n');
  });
  it('splits lines that were typed ahead', async () => {
    const { rich } = await mount('');
    rich.insertText('one\ntwo');
    expect(rich.getMarkdown().trim()).toBe('one\n\ntwo');
  });
  it('puts a picked person in place of what was typed', async () => {
    const { rich } = await mount('');
    rich.insertText('hi @gr');
    expect(rich.textBeforeCaret()).toBe('hi @gr');
    rich.replaceBeforeCaret(3, '@grace ');
    expect(rich.getMarkdown()).toMatch(/^hi @grace/);
  });
  it('mentions nobody after an escaped @ or in code', async () => {
    const escaped = await mount('\\@ad');
    escaped.rich.focus();
    expect(escaped.rich.textBeforeCaret()).not.toContain('@');
    const code = await mount('```\n@ad\n```');
    code.rich.focus();
    expect(code.rich.textBeforeCaret()).toBeNull();
  });
});

describe('safety', () => {
  it('shows HTML as text', async () => {
    const { root } = await mount(TEXTS.html);
    expect(root.querySelector('script, b, [onclick]')).toBeNull();
    expect(root.textContent).toContain('<script>alert(1)</script>');
  });
  it('loads no remote image unless asked to, and never an unsafe one', async () => {
    const text = '![x](https://tracker.example/p.png)\n\n![y](javascript:alert(1))\n\n:::figure\n![z](https://tracker.example/q.png)\n:::\n';
    const off = await mount(text);
    expect(off.root.querySelector('img[src]')).toBeNull();
    const on = await mount(text, { remoteImages: () => true });
    const sources = [...on.root.querySelectorAll('img[src]')].map((i) => i.src);
    expect(sources.length).toBeGreaterThan(0);
    expect(sources.every((s) => s.startsWith('https://tracker.example/'))).toBe(true);
  });
  it.each([['tab', '\t'], ['entity', '&Tab;'], ['line end', '&NewLine;'], ['backslash', '\\']])('is not fooled by another site spelled as a path (%s)', async (_, trick) => {
    const { root, rich } = await mount(`![a](</${trick}/evil.example/1.png>) [b](</${trick}/evil.example/x>)\n\n:::figure\n![a](</${trick}/evil.example/2.png>)\n:::\n`);
    rich.view.pasteHTML('<p><a href="/\t/evil.example/y">c</a><img src="/\t/evil.example/3.png"></p>');
    expect(root.querySelector('img[src], a[href]')).toBeNull();
  });
  it('makes no link to an unsafe address', async () => {
    const { root, rich } = await mount('[x](javascript:alert(1)) [y](data:text/html,1)\n');
    expect([...root.querySelectorAll('a[href]')].map((a) => a.getAttribute('href')).join()).not.toMatch(/javascript|data:/);
    rich.focus();
    rich.setLink('javascript:alert(1)');
    expect(root.innerHTML).not.toMatch(/href="javascript/);
  });
});
