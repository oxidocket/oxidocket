// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

import { afterEach, describe, expect, it, vi } from 'vitest';
import vectors from '../../../crates/oxidocket/tests/fixtures/markdown_blocks.json';
import { expectLinear } from '../lib/testing.js';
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

  it.each(Object.entries(TEXTS).filter(([, t]) => t))('stays beside an edit: %s', async (_, text) => {
    const { rich } = await mount(`${text.trimEnd()}\n\nLast words\n`);
    rich.focus();
    rich.insertText('!');
    const out = rich.getMarkdown();
    expect(out.startsWith(text.trimEnd())).toBe(true);
    expect(out.trimEnd().endsWith('Last words!')).toBe(true);
  });

  it.each(vectors.cases.filter((v) => v.markdown).map((v) => [v.name, v.markdown]))('means the same with Windows line ends, also beside an edit: %s', async (_, text) => {
    const windows = `${text.trimEnd()}\n\nLast words\n`.replaceAll('\n', '\r\n');
    const { rich, root } = await mount(windows);
    const blocks = (el) => [...el.querySelectorAll('[data-layout], .md-figure, .md-file, .md-table, .md-columns')].map((b) => b.className || b.dataset.layout);
    expect(blocks(root)).toEqual(blocks((await mount(windows.replaceAll('\r', ''))).root));
    expect(rich.getMarkdown()).toBe(windows);
    rich.focus();
    rich.insertText('!');
    expect(rich.getMarkdown()).toBe(windows.replace('Last words', 'Last words!'));
  });
  it('keeps the line ends of every line when they are mixed', async () => {
    const text = 'One\r\ntwo\n\n* a\r\n* b\n\r\n:::figure\r\n![x](/a.png)\n:::\r\n\nLast\r\n';
    const { rich } = await mount(text);
    rich.focus();
    rich.insertText('!');
    expect(rich.getMarkdown()).toBe(text.replace('Last', 'Last!'));
  });
  it.each([
    ['at the end', 'Intro\n\n[//]: # (Generated, see OXI-1)', 'Intro!\n\n[//]: # (Generated, see OXI-1)'],
    ['at the end, with a line end', 'Intro\n\n[a]: /x\n[b]: /y\n', 'Intro!\n\n[a]: /x\n[b]: /y\n'],
    ['at the start', '[//]: # (first)\n\nIntro', '[//]: # (first)\n\nIntro!'],
    ['in the middle', 'One\n\n[a]: /x "T"\n\nIntro', 'One\n\n[a]: /x "T"\n\nIntro!'],
    ['in a list item', 'Intro\n\n- a\n\n  [a]: /x\n', null],
    ['in a quote', '> q\n>\n> [a]: /x\n> "T"\n\nIntro', null],
    ['in a column', '::::columns\n:::column\nq\n\n[a]: /x\n:::\n:::column\nr\n:::\n::::\n\nIntro', null],
  ])('keeps a link definition nothing uses: %s', async (_, text, after) => {
    const { rich } = await mount(text);
    let at = -1;
    rich.view.state.doc.descendants((node, pos) => void (node.isText && node.text === 'Intro' && (at = pos + 5)));
    rich.view.dispatch(rich.view.state.tr.insertText('!', at));
    expect(rich.getMarkdown()).toBe(after ?? text.replace('Intro', 'Intro!'));
  });
  it('keeps a definition whose own block was edited', async () => {
    const { rich } = await mount('> quote\n>\n> [a]: /x\n\nEnd');
    rich.view.dispatch(rich.view.state.tr.insertText('!', 7));
    expect(rich.getMarkdown()).toMatch(/!/);
    expect(rich.getMarkdown()).toMatch(/^(> )?\[a\]: \/x$/m);
  });
  it('is empty once everything is deleted', async () => {
    const { rich } = await mount('Intro\n\n[a]: /x');
    rich.view.dispatch(rich.view.state.tr.delete(0, rich.view.state.doc.content.size));
    expect(rich.getMarkdown()).toBe('');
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

describe('text made to be slow', () => {
  it.each([
    ['a word', 'a'],
    ['words with underscores', 'b_a'],
    ['dots', 'a.'],
    ['spaces', '  a'],
    ['a bare URL with punctuation', 'www.a!!!'],
  ])('opens, takes keys and is written in time that grows with its length: %s', async (_, unit) => {
    await expectLinear(
      (n) => unit.repeat(n / unit.length),
      async (text) => {
        const { rich } = await mount(text);
        rich.focus();
        rich.insertText('x');
        rich.getMarkdown();
        open.pop().destroy();
      },
      4_000,
    );
  });
  it('reads absurdly many delimiters as the reading view does, and keeps them', async () => {
    const text = `${'*a* '.repeat(200)}\n\n*b*\n`;
    const { rich, root } = await mount(text);
    expect(root.querySelectorAll('em').length).toBe(1);
    expect(root.textContent).toContain('*a* *a*');
    rich.focus();
    rich.insertText('!');
    expect(rich.getMarkdown()).toBe(text.replace('*b*', '*b!*'));
  });
});

describe('HTML, which is text here', () => {
  const retype = async (text, typed) => {
    for (const char of typed) {
      const { rich } = await mount(text);
      rich.focus();
      rich.insertText(char);
      text = rich.getMarkdown();
    }
    return text;
  };
  it.each([
    ['a comment over several lines', 'A\n\n<!-- a\n\nb -->'],
    ['a script', '<script>\n\nx\n</script>'],
  ])('is written back as it was after typing behind it: %s', async (_, text) => {
    expect(await retype(text, '!?x')).toBe(`${text}!?x`);
  });
  it('has no character codes for line ends when it is no longer HTML', async () => {
    const { rich } = await mount('<!-- a\n\nb -->');
    rich.view.dispatch(rich.view.state.tr.delete(11, 14));
    expect(rich.getMarkdown().trimEnd()).toBe('\\<!-- a\nb');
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
