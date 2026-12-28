// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

import { afterEach, describe, expect, it, vi } from 'vitest';
import vectors from '../../../crates/oxidocket/tests/fixtures/markdown_blocks.json';
import { undo } from '@milkdown/prose/history';
import { AllSelection, NodeSelection, TextSelection } from '@milkdown/prose/state';
import { renderMarkdown } from '../lib/markdown.js';
import { expectLinear } from '../lib/testing.js';
import { seenIn, seenInHtml } from './readingView.js';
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
  it.each([
    ['aaaa', 'aa', 4, 2],
    ['aaaa', 'aa', 3, 2],
    ['one one', 'one', 7, 3],
  ])('keeps the caret where what repeats could be either end: %s to %s', async (from, to, at, then) => {
    const { rich } = await mount(from);
    rich.focus();
    rich.view.dispatch(rich.view.state.tr.setSelection(TextSelection.create(rich.view.state.doc, at + 1)));
    rich.setMarkdown(to);
    expect(rich.view.state.selection.head).toBe(then + 1);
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
  it('writes empty paragraphs and headings anywhere', async () => {
    const { rich } = await mount('x');
    const { schema, doc } = rich.view.state;
    const { paragraph, heading, blockquote, bullet_list: list, list_item: item } = schema.nodes;
    const empty = () => paragraph.create();
    const nested = [blockquote.create(null, [empty(), blockquote.create(null, empty())]), list.create(null, item.create(null, [empty(), list.create(null, item.create({ checked: false }, empty()))])), heading.create({ level: 2 })];
    rich.view.dispatch(rich.view.state.tr.insert(doc.content.size, nested));
    expect(() => rich.getMarkdown()).not.toThrow();
    expect(rich.getMarkdown()).toContain('##');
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
    rich.replaceBeforeCaret(3, { text: '@grace' });
    rich.insertText('there');
    expect(rich.getMarkdown()).toBe('hi @grace there');
  });
  it('puts in a link to a picked page, and goes on after it as text', async () => {
    const { rich } = await mount('**read** and more');
    rich.view.dispatch(rich.view.state.tr.setSelection(TextSelection.create(rich.view.state.doc, 5)));
    rich.insertText(' [[in');
    rich.replaceBeforeCaret(4, { text: 'a [b] *c* @ada', href: '/p/k7m2qx9a' });
    rich.insertText('now');
    const text = rich.getMarkdown();
    expect(text).toBe('**read [a \\[b\\] \\*c\\* \\@ada](/p/k7m2qx9a)now** and more');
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

// Each of these was once saved as something else (randomEdits.test.js).
it('says what kind of change it was, for the suggestions', async () => {
  const onselect = vi.fn();
  const { rich } = await mount('- one', { onselect });
  const { view } = rich;
  const how = () => onselect.mock.lastCall[1];
  expect(how()).toBe('caret');
  rich.focus();
  rich.insertText(' @gr');
  expect(how()).toBe('insert');
  view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, 4)));
  expect(how()).toBe('caret');
  view.dispatch(view.state.tr.delete(3, 4));
  expect(how()).toBe('delete');
  undo(view.state, view.dispatch);
  expect(how()).toBe('change');
  rich.focus();
  rich.replaceBeforeCaret(3, { text: '@grace' });
  expect(how()).toBe('change');
  view.pasteText('x @gr');
  expect(how()).toBe('change');
  expect(rich.caret).toEqual({ at: view.state.selection.from, after: '' });
  const numbered = await mount('1. one\n2. two', { onselect });
  const { state } = numbered.rich.view;
  // Milkdown numbers what is left, which is no edit of its own.
  numbered.rich.view.dispatch(state.tr.delete(1, 1 + state.doc.child(0).child(0).nodeSize));
  expect(how()).toBe('delete');
});
it('scrolls the caret out from under the bars', async () => {
  vi.stubGlobal('scrollBy', vi.fn());
  document.documentElement.style.scrollPaddingTop = '100px';
  try {
    const { rich } = await mount('one');
    rich.focus();
    rich.insertText('!');
    await Promise.resolve();
    expect(scrollBy).toHaveBeenLastCalledWith({ top: -100, behavior: 'instant' });
  } finally {
    vi.unstubAllGlobals();
    document.documentElement.removeAttribute('style');
  }
});

describe('what is saved is what was shown', () => {
  const text = (value, ...marks) => ({ type: 'text', text: value, ...(marks.length && { marks: marks.map((m) => (typeof m === 'string' ? { type: m } : m)) }) });
  const link = (href) => ({ type: 'link', attrs: { href } });
  const p = (...content) => ({ type: 'paragraph', content });
  const br = { type: 'hardbreak', attrs: { isInline: false } };
  const list = (type, ...items) => ({ type, attrs: { spread: false }, content: items.map(({ checked = null, content }) => ({ type: 'list_item', attrs: { checked, spread: false }, content })) });
  const task = (...content) => list('bullet_list', { checked: false, content: [p(...content)] });
  const table = (...rows) => ({ type: 'table', content: rows.map((cells, y) => ({ type: y ? 'table_row' : 'table_header_row', content: cells.map((c) => ({ type: y ? 'table_cell' : 'table_header', content: [p(...c)] })) })) });
  const cell = [text('a')];
  it.each([
    ['a no-break space at the start of a task', [task(text('\u00a0open'))], '- [ ] &nbsp;open'],
    ['another such space there', [task(text('\u3000open'))], '- [ ] &#x3000;open'],
    ['a task of nothing else', [task(text('\u00a0'))], '- [ ] &nbsp;'],
    ['a last line of nothing else', [p(text('a'), br, text('\u00a0'))], 'a  \n&nbsp;'],
    ['`<` after the start of an address', [p(text('www.<b>x.org, https://<b>x'))], 'www&#46;\\<b>x.org, https&#58;//\\<b>x'],
    ['Markdown where the host of an address would be', [p(text('https://**b** x'))], 'https://\\*\\*b\\*\\* x'],
    ['an address in brackets before a link', [p(text('www.x.org/a[r]'), text('page', link('/p/k7m2qx9a')))], 'www&#46;x.org/a[r][page](/p/k7m2qx9a)'],
    ['a backslash in an address that is the text of a link', [p(text('https://x.io\\/b', link('/b')))], '[https&#58;//x.io\\\\/b](/b)'],
    ['asterisks in one', [p(text('https://x.io/*a* b', link('/b')))], null],
    ['a line break at the end of a link, before another', [p(text('a', link('/b')), { ...br, marks: [link('/b')] }, br, text('b'))], '[a](/b)  \n\\\nb'],
    ['a line end there, before a line break', [p(text('a', link('/b')), { type: 'hardbreak', marks: [link('/b')] }, br, text('b'))], '[a](/b)\n\\\nb'],
    ['one at its start', [p(text('a'), { ...br, marks: [link('/b')] }, text('b', link('/b')))], 'a  \n[b](/b)'],
    ['a link of line breaks only', [p(text('a'), { ...br, marks: [link('/b')] }, text('b'))], 'a  \nb'],
    ['a backslash before an address before a link', [p(text('a\\https://x.org'), text('b', link('/b')))], 'a\\\\<https://x.org>[b](/b)'],
    ['an asterisk in an address in italic', [p(text('i www.x.org*t', 'emphasis'))], '*i www&#46;x.org\\*t*'],
    ['an open bracket in an address before a link', [p(text('www.x.org(O'), text('b', link('/b')))], '[www.x.org(O](http://www.x.org\\(O)[b](/b)'],
    ['a line of a heading like a layout block', [{ type: 'heading', attrs: { level: 1 }, content: [text('a'), { type: 'hardbreak' }, text(':::figure')] }], 'a\n\\:::figure\n========='],
    ['an address before what is left of a tag', [p(text('x https://x.org/a'), text('/b>', 'raw_html'), text('```'))], 'x https://x.org/a/b>```'],
    ['a line of only `|` in a heading', [{ type: 'heading', attrs: { level: 1 }, content: [text('|'), br, text('b')] }], '\\|  \nb\n='],
    ['one after a line break', [{ type: 'heading', attrs: { level: 1 }, content: [text('a'), br, text('|')] }], 'a  \n\\|\n='],
    ['bold and italic that end in a word', [p(text('no ', 'emphasis'), text('a', 'emphasis', 'strong'), text('b', 'emphasis'), text('b'))], '*no **a**&#x62;*&#x62;'],
    ['and that start in one', [p(text('b'), text('b', 'emphasis'), text('a', 'emphasis', 'strong'), text(' no', 'emphasis'))], '&#x62;*&#x62;**a** no*'],
    ['the same the other way around', [p(text('no ', 'strong'), text('a', 'strong', 'emphasis'), text('bc', 'strong'), text('b'))], '**no *a*&#x62;c**&#x62;'],
    ['code marks in an address before struck out text', [p(text('www.x.org```/a_~'), text('s', 'strike_through'))], null],
    ['the same before a link', [p(text('www.x.org`/a'), text('s`', link('/b')))], null],
    ['a backslash at the end of an address before a link', [p(text('www.x.\\'), text('b', link('/b')))], null],
    ['an item of only `|` in a list', [list('bullet_list', { content: [p(text('b')), list('bullet_list', { content: [p(text('|'))] })] })], '- b\n  - \\|'],
    ['an `@` in a web address before a link', [p(text('https://x.org/@ada'), text('b', link('/b')))], '<https://x.org/@ada>[b](/b)'],
    ['and in one without its scheme', [p(text('www.x.org/@ada'), text('b', link('/b')))], '[www.x.org/@ada](http://www.x.org/@ada)[b](/b)'],
    ['a `>` in a web address before a link', [p(text('https://x.org/>a'), text('b', link('/b')))], null],
    ['a mail address before a link', [p(text('ada@example.com'), text('b', link('/b')))], 'ada@example.com[b](/b)'],
    ['no address after a letter', [p(text('xhttps://x.org[a](/b) &amp;'))], null],
    ['one after any other', [p(text('éhttps://x.org/~u/*x'))], 'éhttps://x.org/~u/*x'],
    ['a tag alone on the first line', [p(text('</b>', 'raw_html'), br, text('*x*'))], '\\</b>  \n\\*x\\*'],
    ['a tag that starts a block', [p(text('<div>', 'raw_html'), text('x', 'strong'))], '\\<div>**x**'],
    ['a no-break space after a line end', [p(text('a'), { type: 'hardbreak' }, text('\u00a0'))], 'a\n&nbsp;'],
    ['bold next to struck out', [p(text('a', 'strong'), text('c', link('/b'), 'strong'), text('d', 'strike_through'))], '**a[c](/b)**~~d~~'],
    ['bold between struck out', [p(text('d', 'strike_through'), text('.', 'strong'), text('e', 'strike_through'))], '~~d~~**.**~~e~~'],
    ['part of a word in bold, in italic', [p(text('x '), text('1 ', 'emphasis'), text('a', 'emphasis', 'strong'), text('b', 'emphasis'), text(' y'))], 'x _1 **a**b_ y'],
    ['and the other way around', [p(text('1 ', 'strong'), text('a', 'emphasis', 'strong'), text('b', 'strong'))], '__1 *a*b__'],
    ['text after a list that ends in a table', [list('ordered_list', { content: [p(text('x')), list('bullet_list', { content: [p(text('y')), table([cell], [cell])] }), p(text('end'))] })], null],
    ['text after a table in an item', [list('ordered_list', { content: [p(text('x')), table([cell], [cell]), p(text('end'))] })], null],
    ['a table that starts with a dash, after text in an item', [list('bullet_list', { content: [p(text('x')), table([[text('-')]], [cell])] })], null],
    ['an address that the reading view does not link, as a link', [p(text('https://über.de', link('https://über.de')))], '[https://über.de](https://über.de)'],
  ])('%s', async (_, content, markdown) => {
    const { rich } = await mount('');
    const { view } = rich;
    const doc = view.state.schema.nodeFromJSON({ type: 'doc', content });
    doc.check();
    view.dispatch(view.state.tr.replaceWith(0, view.state.doc.content.size, doc.content));
    const saved = rich.getMarkdown();
    if (markdown !== null) expect(saved.trimEnd()).toBe(markdown);
    const reader = await mount(saved);
    expect(seenIn(reader.rich.view.state.doc)).toEqual(seenIn(doc));
    expect(seenInHtml(renderMarkdown(saved))).toEqual(seenIn(doc));
  });
  it('code with a backtick in a link keeps its text and the link', async () => {
    const { rich } = await mount('');
    const { state } = rich.view;
    rich.view.dispatch(state.tr.replaceWith(0, state.doc.content.size, state.schema.nodeFromJSON(p(text('a`b', 'inlineCode', link('/b')), text('c', link('/b'))))));
    expect(rich.getMarkdown().trim()).toBe('[a\\`bc](/b)');
  });
  it('code with `\\|` in a table keeps its text, though not that it is code', async () => {
    const { rich } = await mount('');
    const { state } = rich.view;
    rich.view.dispatch(state.tr.replaceWith(0, state.doc.content.size, state.schema.nodeFromJSON(table([cell], [[text('a\\|b', 'inlineCode'), text(' '), text('c|d', 'inlineCode')]]))));
    const saved = rich.getMarkdown();
    expect(saved).toContain('| a\\\\\\|b `c\\|d` |');
    const box = document.createElement('div');
    box.innerHTML = renderMarkdown(saved);
    expect(box.querySelector('td').textContent).toBe('a\\|b c|d');
  });
});

describe('the clipboard', () => {
  const paste = ({ view }, text, more = {}) => {
    const e = new Event('paste', { bubbles: true, cancelable: true });
    e.clipboardData = { getData: (type) => ({ 'text/plain': text, ...more })[type] ?? '', files: [], types: ['text/plain'] };
    view.dom.dispatchEvent(e);
  };
  const select = ({ view }, from, to) => view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, from, to)));
  it('leaves a list the kind it is when an item of another is pasted into it', async () => {
    const { rich } = await mount('- one\n- two');
    rich.view.dispatch(rich.view.state.tr.setSelection(NodeSelection.create(rich.view.state.doc, 1)));
    paste(rich, '1. a\n\n   b');
    rich.insertText('x');
    expect(rich.getMarkdown()).toMatch(/^- a\n\n {2}bx\n- two/);
    const numbered = await mount('1. one\n2. two');
    numbered.rich.view.dispatch(numbered.rich.view.state.tr.setSelection(NodeSelection.create(numbered.rich.view.state.doc, 1)));
    paste(numbered.rich, '- a\n\n  b');
    numbered.rich.insertText('x');
    expect(numbered.rich.getMarkdown()).toMatch(/^1\. a\n\n {3}bx\n2\. two/);
  });
  it('keeps the ticks of tasks that get numbers', async () => {
    const { rich } = await mount('- [x] a\n- [ ] b\n  - [x] c\n');
    rich.focus('start');
    rich.run('numbers');
    expect(rich.getMarkdown().trimEnd()).toBe('1. [x] a\n2. [ ] b\n   - [x] c');
    undo(rich.view.state, rich.view.dispatch);
    expect(rich.getMarkdown()).toBe('- [x] a\n- [ ] b\n  - [x] c\n');
  });
  it.each([['bullets', '- [x] a\n- [ ] b\n'], ['numbers', '1. [x] a\n2. [ ] b\n']])('takes the ticks off with %s, and one undo brings them back', async (action, text) => {
    const { rich } = await mount(text);
    rich.focus('start');
    rich.run(action);
    expect(rich.getMarkdown()).not.toContain('[x]');
    undo(rich.view.state, rich.view.dispatch);
    expect(rich.getMarkdown()).toBe(text);
  });
  it('can undo a tick right after a paste into a numbered list', async () => {
    const { rich, root } = await mount('1. one');
    rich.focus();
    paste(rich, '- [ ] a\n- [ ] b');
    const before = rich.getMarkdown();
    const box = root.querySelectorAll('input[type=checkbox]');
    [...box].at(-1).click();
    expect(rich.getMarkdown()).toBe(before.replace('[ ] b', '[x] b'));
    undo(rich.view.state, rich.view.dispatch);
    expect(rich.getMarkdown()).toBe(before);
  });
  it('links the selected text to a pasted address', async () => {
    const { rich } = await mount('see here now');
    select(rich, 5, 9);
    paste(rich, 'https://example.com/a');
    expect(rich.getMarkdown()).toBe('see [here](https://example.com/a) now');
  });
  it('does not link it to an address that is not what it says', async () => {
    const { rich } = await mount('see here now');
    select(rich, 5, 9);
    paste(rich, 'https://good.example@evil.example/');
    expect(rich.getMarkdown()).not.toContain('](');
  });
  it('gives Markdown to other programs', async () => {
    const { rich } = await mount('One **two** three\n\n- a\n- b\n');
    const copied = () => rich.view.serializeForClipboard(rich.view.state.selection.content()).text;
    select(rich, 1, 8);
    expect(copied()).toBe('One **two**');
    rich.view.dispatch(rich.view.state.tr.setSelection(new AllSelection(rich.view.state.doc)));
    expect(copied()).toBe('One **two** three\n\n- a\n- b');
  });
  it('drops a paste that the browser finishes after the editor is gone', async () => {
    const errors = [];
    const note = (e) => (e.preventDefault(), errors.push(e.error?.message ?? e.message));
    window.addEventListener('error', note);
    const late = (e) => errors.push(e.message);
    process.on('uncaughtException', late);
    try {
      for (const text of ['One', '```\nOne\n```']) {
        const { rich } = await mount(text);
        rich.focus();
        paste(rich, '');
        // The element that catches what the browser pastes by itself.
        const target = rich.view.dom.parentNode.lastChild;
        expect(target).not.toBe(rich.view.dom);
        if ('value' in target) target.value = 'late';
        else target.innerHTML = '<p>late</p>';
        await rich.destroy();
      }
      await new Promise((done) => setTimeout(done, 120));
    } finally {
      window.removeEventListener('error', note);
      process.off('uncaughtException', late);
    }
    expect(errors).toEqual([]);
  });
  it('reads pasted text as Markdown and keeps the spaces around part of a line', async () => {
    const { rich } = await mount('One');
    rich.focus();
    paste(rich, ' **two** ');
    paste(rich, 'three');
    expect(rich.getMarkdown()).toBe('One **two** three');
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

describe('tables', () => {
  const TABLE = '| a | b | c |\n| :- | - | -: |\n| 1 | 2 | 3 |\n| 4 | 5 | 6 |';
  /** Put the caret in the cell with this text and run the actions, each where the last one left it. */
  const after = async (markdown, cell, ...actions) => {
    const { rich } = await mount(markdown);
    const { doc, tr } = rich.view.state;
    let at = 0;
    doc.descendants((node, pos) => void (node.isText && node.text === cell && (at = pos)));
    rich.view.dispatch(tr.setSelection(TextSelection.create(doc, at)));
    for (const action of actions) rich.run(action);
    rich.view.state.doc.check();
    const text = rich.getMarkdown().trimEnd();
    // What is written is read as the same again.
    expect((await mount(text)).rich.view.state.doc.toString().replace(/, paragraph\)$/, ')')).toBe(rich.view.state.doc.toString().replace(/, paragraph\)$/, ')'));
    return text;
  };
  it.each([
    ['a row', '4', ['deleteRow'], '| a | b | c |\n| :- | - | -: |\n| 1 | 2 | 3 |'],
    ['the header: the next row takes its place', 'b', ['deleteRow'], '| 1 | 2 | 3 |\n| :- | - | -: |\n| 4 | 5 | 6 |'],
    ['the header, twice', 'b', ['deleteRow', 'deleteRow'], '| 4 | 5 | 6 |\n| :- | - | -: |\n| | | |'],
    ['every row under the header', '1', ['deleteRow', 'deleteRow'], '| a | b | c |\n| :- | - | -: |\n| | | |'],
    ['and once more: the table', '1', ['deleteRow', 'deleteRow', 'deleteRow'], ''],
    ['the header until nothing is left: the table', 'b', ['deleteRow', 'deleteRow', 'deleteRow', 'deleteRow'], ''],
    ['a column', '5', ['deleteColumn'], '| a | c |\n| :- | -: |\n| 1 | 3 |\n| 4 | 6 |'],
    ['a column from its header', 'c', ['deleteColumn'], '| a | b |\n| :- | - |\n| 1 | 2 |\n| 4 | 5 |'],
    ['every column: the table', 'a', ['deleteColumn', 'deleteColumn', 'deleteColumn'], ''],
    ['the table', '1', ['deleteTable'], ''],
  ])('removes %s', async (_, cell, actions, text) => {
    expect(await after(TABLE, cell, ...actions)).toBe(text);
    // In a layout block and beside other text, too.
    const block = text && `:::table\n${text}\n:::\n\n`;
    expect(await after(`:::table\n${TABLE}\n:::\n\nend`, cell, ...actions)).toBe(`${block}end`);
  });
  it('adds a row and a column', async () => {
    expect(await after(TABLE, '2', 'rowAfter')).toBe('| a | b | c |\n| :- | - | -: |\n| 1 | 2 | 3 |\n| | | |\n| 4 | 5 | 6 |');
    expect(await after(TABLE, '2', 'columnAfter')).toBe('| a | b | | c |\n| :- | - | - | -: |\n| 1 | 2 | | 3 |\n| 4 | 5 | | 6 |');
  });
  it.each([
    ['its own column goes', '2', ['deleteColumn'], ':::table'],
    ['a column before it goes', '1', ['deleteColumn'], ':::table{sort=1 dir=desc type=number}'],
    ['a column after it goes', '3', ['deleteColumn'], ':::table{sort=2 dir=desc type=number}'],
    ['a column comes before it', '1', ['columnAfter'], ':::table{sort=3 dir=desc type=number}'],
    ['a column comes after it', '2', ['columnAfter'], ':::table{sort=2 dir=desc type=number}'],
    ['the header goes', 'a', ['deleteRow'], ':::table{sort=2 dir=desc type=number}'],
  ])('keeps the saved sort on its column when %s', async (_, cell, actions, opening) => {
    expect((await after(`:::table{sort=2 dir=desc type=number}\n${TABLE}\n:::`, cell, ...actions)).split('\n')[0]).toBe(opening);
  });
  it.each([
    ['ascending, with the kind it finds', TABLE, '4', ['sortAsc'], `:::table{sort=1 type=number}\n${TABLE}\n:::`],
    ['descending', TABLE, '2', ['sortDesc'], `:::table{sort=2 dir=desc type=number}\n${TABLE}\n:::`],
    ['by another column than before', `:::table{sort=3 dir=desc}\n${TABLE}\n:::`, 'b', ['sortAsc'], `:::table{sort=2 type=number}\n${TABLE}\n:::`],
    ['the other way round, still of the kind the author gave', `:::table{sort=2}\n${TABLE}\n:::`, '2', ['sortDesc'], `:::table{sort=2 dir=desc}\n${TABLE}\n:::`],
    ['of the kind the author says', TABLE, '4', ['sortDesc', 'asText'], `:::table{sort=1 dir=desc}\n${TABLE}\n:::`],
    ['of a kind only once they are ordered', TABLE, '4', ['asDate'], TABLE],
    ['as written again', TABLE, '4', ['sortDesc', 'sortOff'], TABLE],
    ['as written, which it was', TABLE, '4', ['sortOff'], TABLE],
    ['not in a list, where no block can be', `- x\n\n  ${TABLE.replaceAll('\n', '\n  ')}`, '4', ['sortAsc'], `- x\n\n  ${TABLE.replaceAll('\n', '\n  ')}`],
  ])('orders the rows for readers %s', async (_, text, cell, actions, expected) => {
    expect(await after(text, cell, ...actions)).toBe(expected);
  });
  it('shows no control character that turns text around, however it is written', async () => {
    const { rich } = await mount('a &#x202e;b `c`\n\n&#x202e;\n\n![&#x202e;knab](https://moc.live/x.png)\n\n:::figure\n![&#x202e;knab](https://moc.live/x.png)\n&#8238;cap\n:::');
    expect(rich.view.dom.outerHTML).not.toMatch(/[\u202a-\u202e\u2066-\u2069]/);
    expect(rich.view.dom.textContent).toContain('Image: knab (moc.live)');
  });

  it.each(['&#x202e;', 'a [&#x202e;](/a) b', 'a **&#x202e;** b', '# &#x202e;', '| &#x202e; | b |\n|---|---|'])('reads a text with nothing but characters it drops: %s', async (text) => {
    const said = ['log', 'warn', 'error'].map((name) => vi.spyOn(console, name).mockImplementation(() => {}));
    try {
      const { rich } = await mount(text);
      // The parser reports what it cannot make a node of, and goes on without it.
      for (const spy of said) expect(spy).not.toHaveBeenCalled();
      expect(rich.view.dom.textContent.replace(/\s+/g, '')).toBe(text.startsWith('a') ? 'ab' : text.startsWith('|') ? 'b' : '');
    } finally {
      for (const spy of said) spy.mockRestore();
    }
  });
  it('says in which order readers see a table, also when the header changes', async () => {
    const { rich } = await mount(`:::table{sort=2 dir=desc type=number}\n${TABLE}\n:::`);
    const note = () => rich.view.dom.querySelector('.table-note').textContent;
    expect(note()).toBe('Readers see this sorted by b, largest first.');
    expect(rich.view.dom.querySelector('.sorted-desc').textContent).toBe('b');
    let at = 0;
    rich.view.state.doc.descendants((node, pos) => void (node.text === 'b' && (at = pos)));
    rich.view.dispatch(rich.view.state.tr.insertText('Price', at, at + 1));
    expect(note()).toBe('Readers see this sorted by Price, largest first.');
  });
  it('puts a rule where a deleted list was, not after the next block', async () => {
    const { rich } = await mount('- a\n- b\n\n```\ncode\n```');
    const { doc, tr } = rich.view.state;
    rich.view.dispatch(tr.setSelection(TextSelection.create(doc, 3, doc.firstChild.nodeSize - 3)));
    rich.run('rule');
    expect(rich.getMarkdown().trimEnd()).toBe('---\n\n```\ncode\n```');
  });
  it('keeps the spelling of the rows nobody touched', async () => {
    const text = '|a    |  b|\n|-----|--:|\n|one  |  1|\n|two  | 22|\n|three|333|\n';
    const { rich } = await mount(text);
    let at = 0;
    rich.view.state.doc.descendants((node, pos) => void (node.text === '22' && (at = pos)));
    rich.view.dispatch(rich.view.state.tr.insertText('x', at));
    expect(rich.getMarkdown()).toBe(text.replace('|two  | 22|', '| two | x22 |'));
  });
  it('is one step to undo', async () => {
    const { rich } = await mount(TABLE);
    rich.view.dispatch(rich.view.state.tr.setSelection(TextSelection.create(rich.view.state.doc, 4)));
    rich.run('deleteColumn');
    undo(rich.view.state, rich.view.dispatch);
    expect(rich.getMarkdown()).toBe(TABLE);
  });
  it.each([['few', '| 3 |'], ['many', '| 4 | 5 | 6 |']])('gives a row with too %s cells back as it was', async (_, row) => {
    const text = '| a | b |\n|---|---|\n' + `${row}\n`;
    const { rich } = await mount(text);
    rich.view.dispatch(rich.view.state.tr.insertText('x', 4));
    expect(rich.getMarkdown()).toContain(row);
    rich.view.dispatch(rich.view.state.tr.delete(4, 5));
    expect(rich.getMarkdown()).toBe(text);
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
  it('makes no link of a pasted one to an unsafe address', async () => {
    const { rich } = await mount('');
    rich.view.pasteHTML('<p><a href="javascript:alert(1)">a</a> <a href="https://user@evil.example/">b</a> <a href="/ok">c</a></p>');
    expect(rich.getMarkdown().trim()).toBe('a b [c](/ok)');
  });
  it('makes no link to an unsafe address', async () => {
    const { root, rich } = await mount('[x](javascript:alert(1)) [y](data:text/html,1)\n');
    expect([...root.querySelectorAll('a[href]')].map((a) => a.getAttribute('href')).join()).not.toMatch(/javascript|data:/);
    rich.focus();
    rich.setLink('javascript:alert(1)');
    expect(root.innerHTML).not.toMatch(/href="javascript/);
  });
});
