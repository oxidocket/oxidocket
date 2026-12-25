// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

// What Markdown cannot say never gets into the document. randomEdits.test.js
// looks for more of the kind; these are the ones people met.
import { TextSelection } from '@milkdown/prose/state';
import { CellSelection } from '@milkdown/prose/tables';
import { afterAll, beforeAll, expect, it } from 'vitest';
import { paste, press, type } from './randomEdits.js';
import { mountRich } from './rich.js';
import { fakeLayout } from './testing.js';

let rich;
beforeAll(async () => {
  fakeLayout();
  rich = await mountRich({ root: document.body, value: '', attributes: () => ({}), remoteImages: () => false, lookup: () => null, onkey: () => false, onselect: () => {}, onchange: () => {} });
});
afterAll(() => rich.destroy());

/** Show `markdown` with the caret after `text`. */
function caretAfter(markdown, text) {
  rich.setMarkdown(markdown);
  const { doc } = rich.view.state;
  let at = null;
  doc.descendants((node, pos) => {
    if (at === null && node.isText && node.text.includes(text)) at = pos + node.text.indexOf(text) + text.length;
  });
  rich.view.dispatch(rich.view.state.tr.setSelection(TextSelection.create(doc, at)));
}
const TABLE = '| a | b |\n|---|---|\n| 1 | 2 |';
const FIGURE = ':::figure\n![i](/a.png)\ncap\n:::';

it.each([
  ['two lines', { 'text/plain': 'l1\nl2' }, '1l1 l2'],
  ['HTML with a line break', { 'text/html': 'l1<br>l2' }, '1l1 l2'],
  ['a hard line break', { 'text/plain': 'l1\\\nl2' }, '1l1 l2'],
  ['two paragraphs', { 'text/plain': 'l1\n\nl2' }, '1l1 l2'],
  ['two HTML paragraphs', { 'text/html': '<p>l1</p><p>l2</p>' }, '1l1 l2'],
  ['a list', { 'text/plain': '- l1\n- l2' }, '1l1 l2'],
])('puts %s into the one table cell', (_, data, cell) => {
  caretAfter(TABLE, '1');
  paste(rich.view, data);
  expect(rich.getMarkdown()).toBe(`| a | b |\n|---|---|\n| ${cell} | 2 |`);
});

it('puts lines into a cell from an insertion, and into every selected cell', () => {
  caretAfter(TABLE, '1');
  rich.insertText('x\ny');
  expect(rich.getMarkdown()).toBe('| a | b |\n|---|---|\n| 1x y | 2 |');
  const cells = [];
  rich.view.state.doc.descendants((node, pos) => void (/^table_(cell|header)$/.test(node.type.name) && cells.push(pos)));
  rich.view.dispatch(rich.view.state.tr.setSelection(CellSelection.create(rich.view.state.doc, cells[2], cells[3])));
  paste(rich.view, { 'text/plain': 'l1\n\nl2' });
  expect(rich.getMarkdown()).toBe('| a | b |\n|---|---|\n| l1 l2 | l1 l2 |');
});

it('gives a pasted table with merged or missing cells a cell in every place', () => {
  rich.setMarkdown('');
  paste(rich.view, { 'text/html': '<table><tr><td colspan="2">w</td></tr><tr><td rowspan="2">1<br>x</td><td>2</td></tr><tr></tr></table>' });
  expect(rich.getMarkdown()).toMatch(/^\| w \| \|\n\|[ :|-]+\|\n\| 1 x \| 2 \|$/);
});

it.each([
  ['a space after an address', ' https://example.com/a ', 'cap https://example.com/a'],
  ['spaces', '  ', 'cap'],
])('writes %s at the end of a caption as nothing', (_, text, caption) => {
  caretAfter(FIGURE, 'cap');
  type(rich.view, text);
  expect(rich.getMarkdown()).toBe(`:::figure\n![i](/a.png)\n${caption}\n:::`);
});

it('leaves no code when the last word after an address in a caption is deleted', () => {
  caretAfter(':::figure\n![i](/a.png)\nsee https://example.com/a x\n:::', 'a x');
  press(rich.view, 'Backspace');
  expect(rich.getMarkdown()).toBe(':::figure\n![i](/a.png)\nsee https://example.com/a\n:::');
});

it('keeps paragraphs pasted into a caption in it, as lines', () => {
  caretAfter(FIGURE, 'cap');
  paste(rich.view, { 'text/plain': 'a\n\nb' });
  expect(rich.getMarkdown()).toBe(':::figure\n![i](/a.png)\ncapa\nb\n:::');
});

it.each([
  ['at the end of a done task, one still to do', '- [x] done\n- [ ] open', 'done', 'new', '- [x] done\n- [ ] new\n- [ ] open'],
  ['in the middle of a done task, one still to do', '- [x] ab', 'a', 'new', '- [x] a\n- [ ] newb'],
  ['in an open task, one still to do', '- [ ] ab', 'ab', 'new', '- [ ] ab\n- [ ] new'],
  ['in a list, an item', '- ab', 'ab', 'new', '- ab\n- new'],
])('starts %s on Enter', (_, markdown, at, text, expected) => {
  caretAfter(markdown, at);
  press(rich.view, 'Enter');
  type(rich.view, text);
  expect(rich.getMarkdown()).toBe(expected);
});

it('leaves a done task done when a line is put above it', () => {
  caretAfter('- [x] done', 'done');
  rich.view.dispatch(rich.view.state.tr.setSelection(TextSelection.create(rich.view.state.doc, 3)));
  press(rich.view, 'Enter');
  expect(rich.getMarkdown()).toBe('-\n- [x] done');
});

it.each([['a\\\nb'], ['a  \nb'], ['a\nb']])('copies the line break of %j as it is', (markdown) => {
  rich.setMarkdown(markdown);
  const { view } = rich;
  const { dom, text } = view.serializeForClipboard(view.state.doc.slice(0));
  expect(text.trim()).toBe(markdown);
  rich.setMarkdown('');
  paste(view, { 'text/html': dom.innerHTML, 'text/plain': text });
  expect(rich.getMarkdown()).toBe(markdown);
});
