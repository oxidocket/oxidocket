// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

// What Markdown cannot say never gets into the document. randomEdits.test.js
// looks for more of the kind; these are the ones people met.
import { NodeSelection, TextSelection } from '@milkdown/prose/state';
import { CellSelection } from '@milkdown/prose/tables';
import { afterAll, beforeAll, expect, it } from 'vitest';
import { accepted } from './accepted.js';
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

const GRID = '| h | i | j |\n|---|---|---|\n| 1 | 2 | 3 |\n| 4 | 5 | 6 |\n| 7 | 8 | 9 |';
/** The words in the cells, row by row: `h,i,j/1,2,3`. */
const cellsShown = () => {
  const rows = [];
  rich.view.state.doc.descendants((node) => void (/^table_(header_)?row$/.test(node.type.name) && rows.push(node.content.content.map((c) => c.textContent).join())));
  return rows.join('/');
};
/** Select the cells from the one with the text `from` to the one with `to`. */
function selectCells(from, to) {
  const at = {};
  rich.view.state.doc.descendants((node, pos) => void (/^table_(cell|header)$/.test(node.type.name) && (at[node.textContent] = pos)));
  rich.view.dispatch(rich.view.state.tr.setSelection(CellSelection.create(rich.view.state.doc, at[from], at[to])));
}
/** What the editor puts on the clipboard for cells, or for part of the text of one cell. */
function copyFrom(from, to) {
  rich.setMarkdown('| one two | b | c |\n|---|---|---|\n| d | e | f |\n| g | h | i |');
  const { view } = rich;
  if (to) selectCells(from, to);
  else {
    let at;
    view.state.doc.descendants((node, pos) => void (node.isText && node.text.includes(from) && (at = pos + node.text.indexOf(from))));
    view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, at, at + from.length)));
  }
  const { dom, text } = view.serializeForClipboard(view.state.selection.content());
  return { 'text/html': dom.innerHTML, 'text/plain': text };
}
// How each program writes the cells it copies.
const PROGRAMS = {
  'a web page': (rows) => `<table>${rows.map((r) => `<tr>${r.map((c) => `<td>${c}</td>`).join('')}</tr>`).join('')}</table>`,
  'a web page with a header': (rows) => `<table><thead><tr>${rows[0].map((c) => `<th>${c}</th>`).join('')}</tr></thead><tbody>${rows.slice(1).map((r) => `<tr>${r.map((c) => `<td>${c}</td>`).join('')}</tr>`).join('')}</tbody></table>`,
  Excel: (rows) => `<html xmlns:x="urn:schemas-microsoft-com:office:excel"><head><style>td{mso-ignore:padding}</style></head><body link=blue><table border=0 cellpadding=0 width=64 style='border-collapse:collapse'><!--StartFragment--><col width=64>${rows.map((r) => `\n <tr height=20>\n${r.map((c) => `  <td height=20 class=xl65 style='height:15pt'>${c}</td>\n`).join('')} </tr>`).join('')}<!--EndFragment--></table></body></html>`,
  'Google Sheets': (rows) => `<meta charset='utf-8'><google-sheets-html-origin><style type="text/css"><!--td {border: 1px solid #cccccc;}--></style><table xmlns="http://www.w3.org/1999/xhtml" cellspacing="0" data-sheets-root="1"><colgroup><col width="100"/></colgroup><tbody>${rows.map((r) => `<tr style="height:21px;">${r.map((c) => `<td style="overflow:hidden;" data-sheets-value="{}">${c}</td>`).join('')}</tr>`).join('')}</tbody></table></google-sheets-html-origin>`,
  Word: (rows) => `<html xmlns:w="urn:schemas-microsoft-com:office:word"><body lang=EN-US><!--StartFragment-->\n<table class=MsoTableGrid border=1>${rows.map((r, y) => `\n <tr style='mso-yfti-irow:${y}'>${r.map((c) => `\n  <td width=208 valign=top>\n  <p class=MsoNormal style='margin-bottom:0in'>${c}<o:p></o:p></p>\n  </td>`).join('')}\n </tr>`).join('')}\n</table>\n<!--EndFragment--></body></html>`,
};
const HTML_OF = (program) => (rows) => ({ 'text/html': PROGRAMS[program](rows), 'text/plain': rows.map((r) => r.join('\t')).join('\n') });
const COPIED = [
  ['one cell', [['A']]],
  ['one row', [['A', 'B']]],
  ['one column', [['A'], ['B']]],
  ['a block', [['A', 'B'], ['C', 'D']]],
  ['a row with an empty cell', [['A', '']]],
  ['a column that ends empty', [['A'], ['']]],
];
const EDITOR = { 'one cell': ['d', 'd', [['d']]], 'one row': ['d', 'e', [['d', 'e']]], 'one column': ['d', 'g', [['d'], ['g']]], 'a block': ['d', 'h', [['d', 'e'], ['g', 'h']]], 'a header': ['b', 'c', [['b', 'c']]], 'a header cell': ['b', 'b', [['b']]], 'a column with its header': ['b', 'h', [['b'], ['e'], ['h']]], 'a table': ['one two', 'i', [['one two', 'b', 'c'], ['d', 'e', 'f'], ['g', 'h', 'i']]] };
const PASTES = [
  ...Object.keys(PROGRAMS).flatMap((program) => COPIED.map(([what, rows]) => [what, program, () => HTML_OF(program)(rows), rows])),
  ...Object.entries(EDITOR).map(([what, [from, to, rows]]) => [what, 'the editor', () => copyFrom(from, to), rows]),
];
/** The grid with `rows` put in from a row and column on. */
function gridWith(rows, top, left) {
  const grid = GRID.split('\n').filter((_, y) => y !== 1).map((l) => l.slice(2, -2).split(' | '));
  rows.forEach((row, y) => row.forEach((text, x) => {
    grid[top + y] ??= [];
    grid[top + y][left + x] = text;
  }));
  const width = Math.max(...grid.map((r) => r.length));
  return grid.map((r) => Array.from({ length: width }, (_, x) => r[x] ?? '').join()).join('/');
}

it.each(PASTES)('writes %s copied from %s, and no other cell', (_, __, copy, rows) => {
  const data = copy();
  for (const [text, top, left] of [['h', 0, 0], ['2', 1, 1], ['4', 2, 0], ['7', 3, 0], ['9', 3, 2]]) {
    caretAfter(GRID, text);
    const before = rich.view.state.doc;
    paste(rich.view, data);
    // One cell at a caret is its text.
    const put = rows.length === 1 && rows[0].length === 1 ? [[text + rows[0][0]]] : rows;
    expect(cellsShown()).toBe(gridWith(put, top, left));
    press(rich.view, 'Mod-z');
    expect(rich.view.state.doc.eq(before)).toBe(true);
  }
  // Selected cells are filled, and only they.
  rich.setMarkdown(GRID);
  selectCells('1', '5');
  paste(rich.view, data);
  const at = (y, x) => rows[y % rows.length][x % rows[0].length];
  expect(cellsShown()).toBe(gridWith([[at(0, 0), at(0, 1)], [at(1, 0), at(1, 1)]], 1, 0));
});

it.each([['one', 'a header'], ['d', 'a cell']])('puts the word %j copied from inside %s in the text', (word) => {
  const data = copyFrom(word);
  for (const [text, top, left] of [['h', 0, 0], ['2', 1, 1], ['9', 3, 2]]) {
    caretAfter(GRID, text);
    paste(rich.view, data);
    expect(cellsShown()).toBe(gridWith([[text + word]], top, left));
  }
  rich.setMarkdown(GRID);
  selectCells('5', '6');
  paste(rich.view, data);
  expect(cellsShown()).toBe(gridWith([[word, word]], 2, 1));
  for (const [markdown, expected] of [['- xy', `- x${word}y`], [FIGURE.replace('cap', 'xy'), FIGURE.replace('cap', `x${word}y`)], ['xy', `x${word}y`]]) {
    caretAfter(markdown, 'x');
    paste(rich.view, data);
    expect(rich.getMarkdown()).toBe(expected);
  }
});

it.each([['one', '| one two | b |\n|---|---|\n| c | d |'], ['c', '| one two | b |\n|---|---|\n| c | d |'], ['one', '- one two'], ['one', '> one two'], ['one', 'one two']])('gives other programs the word %j from %j as it is', (word, markdown) => {
  caretAfter(markdown, word);
  const { view } = rich;
  const { to } = view.state.selection;
  expect(view.serializeForClipboard(view.state.doc.slice(to - word.length, to, true)).text).toBe(word);
});

it.each(PASTES)('makes a table of %s copied from %s', (_, __, copy, rows) => {
  const data = copy();
  rich.setMarkdown('');
  paste(rich.view, data);
  const shown = [...rows, ...(rows.length === 1 ? [rows[0].map(() => '')] : [])];
  expect(cellsShown()).toBe(shown.map((r) => r.join()).join('/'));
});

it.each([
  ['paragraphs', '<p class=MsoNormal>B<o:p></o:p></p>\n<p class=MsoNormal>C</p>', 'B C'],
  ['a list', 'B<ul><li>C</li><li>D</li></ul>E', 'B C D E'],
  ['a table', '<table><tr><td>B</td><td>C</td></tr></table>', 'B C'],
  ['bold in the middle', '<p>B <b>C</b> D</p>', 'B C D'],
  ['a heading, code and a rule', '<h2>B</h2><hr><pre>C\nD</pre>', 'B C D'],
])('keeps a pasted cell with %s one cell', (_, html, text) => {
  const data = { 'text/html': `<table><tr><td>A</td><td>${html}</td></tr><tr><td>X</td><td>Y</td></tr></table>` };
  rich.setMarkdown('');
  paste(rich.view, data);
  expect(cellsShown()).toBe(`A,${text}/X,Y`);
  caretAfter(GRID, '4');
  paste(rich.view, data);
  expect(cellsShown()).toBe(gridWith([['A', text], ['X', 'Y']], 2, 0));
});

it.each([['---'], ['*** '], ['|2x2| '], ['- '], ['# '], ['> '], ['1. '], ['```'], ['``` '], ['[ ] ']])('takes %j typed in a cell or caption for text', (typed) => {
  for (const markdown of ['| a | b |\n|---|---|\n| x | 2 |', ':::figure\n![i](/a.png)\nx\n:::']) {
    caretAfter(markdown, 'x');
    const { view } = rich;
    press(view, 'Backspace');
    const kinds = () => {
      const all = [];
      view.state.doc.descendants((node) => void (node.isBlock && all.push(node.type.name)));
      return all;
    };
    const before = kinds();
    type(view, typed);
    expect(kinds()).toEqual(before);
    expect(view.state.selection.$from.parent.textContent).toBe(typed);
  }
});

it('formats no text elsewhere when a `*` replaces a selected block', () => {
  rich.setMarkdown('2 \\* 3\n\n::file[a]{ref=0197f0a2-1111-7abc-8def-0123456789ab}');
  const { view } = rich;
  view.dispatch(view.state.tr.setSelection(NodeSelection.create(view.state.doc, view.state.doc.firstChild.nodeSize)));
  type(view, '*');
  expect(view.state.doc.firstChild.textContent).toBe('2 * 3');
  expect(rich.getMarkdown()).toMatch(/^2 \\?\* 3\n/);
});

it('still makes blocks of what is typed elsewhere', () => {
  rich.setMarkdown('');
  type(rich.view, '- a');
  expect(rich.getMarkdown()).toBe('- a');
  rich.setMarkdown('');
  type(rich.view, '---');
  expect(rich.view.state.doc.firstChild.type.name).toBe('hr');
});

it('makes one line of the description of a pasted image', () => {
  rich.setMarkdown('');
  paste(rich.view, { 'text/html': '<img src="/b.png" alt="x\ny" title="t\nu">' });
  expect(rich.getMarkdown()).toBe('![x y](/b.png "t u")');
});

it('gives a pasted table with merged or missing cells a cell in every place', () => {
  rich.setMarkdown('');
  paste(rich.view, { 'text/html': '<table><tr><td colspan="2">w</td></tr><tr><td rowspan="2">1<br>x</td><td>2</td></tr><tr></tr></table>' });
  expect(rich.getMarkdown()).toMatch(/^\| w \| \|\n\|[ :|-]+\|\n\| 1 x \| 2 \|$/);
});

it.each([
  ['only a header', '<table><tr><th>a</th></tr></table>', /^\| a \|\n\|[ :|-]+\|\n\| \|$/],
  ['a cell said to be a billion columns wide', '<table><tr><td colspan="1000000000">a</td></tr><tr><td>b</td></tr></table>', /^\| a \|/],
])('takes a pasted table with %s', (_, html, expected) => {
  rich.setMarkdown('');
  const start = performance.now();
  paste(rich.view, { 'text/html': html });
  expect(rich.getMarkdown()).toMatch(expected);
  expect(performance.now() - start).toBeLessThan(2000);
});

it('takes a cell said to go on below the table for one of its row', () => {
  rich.setMarkdown('');
  paste(rich.view, { 'text/html': '<table><tr><td>a</td></tr><tr><td rowspan="3">b</td></tr></table>' });
  rich.view.state.doc.descendants((node) => void (node.type.name === 'table_cell' && expect(node.attrs.rowspan).toBe(1)));
  expect(cellsShown()).toBe('a/b');
});

it('writes the cells of a table block that is copied as a whole', () => {
  rich.setMarkdown(':::table{sort=1 dir=asc}\n| A | B |\n|---|---|\n| C | D |\n:::');
  const { view } = rich;
  const { dom, text } = view.serializeForClipboard(NodeSelection.create(view.state.doc, 0).content());
  caretAfter(GRID, '1');
  paste(view, { 'text/html': dom.innerHTML, 'text/plain': text });
  expect(cellsShown()).toBe(gridWith([['A', 'B'], ['C', 'D']], 1, 0));
});

it('caps how many cells a merged one becomes, and takes `rowspan=0` for one row', () => {
  rich.setMarkdown('');
  paste(rich.view, { 'text/html': '<table><tr><td colspan="900" rowspan="0">a</td></tr><tr><td>b</td></tr></table>' });
  const table = rich.view.state.doc.firstChild;
  expect(table.firstChild.childCount).toBe(50);
  expect(table.textContent).toBe('ab');
});

it.each([['a rule', { 'text/html': '<hr>' }], ['a file card', { 'text/plain': '::file[a]{ref=0197f0a2-1111-7abc-8def-0123456789ab}' }]])('puts nothing in a cell or caption for %s, and takes nothing out', (_, data) => {
  for (const [markdown, text] of [[TABLE, '1'], [FIGURE, 'cap']]) {
    caretAfter(markdown, text);
    const before = rich.view.state.doc;
    paste(rich.view, data);
    expect(rich.view.state.doc.eq(before)).toBe(true);
  }
});

it.each([[':::'], ['::file'], ['::::columns']])('keeps the figure whole with %j in its caption', (text) => {
  caretAfter(FIGURE, 'cap');
  press(rich.view, 'Shift-Enter');
  type(rich.view, text);
  const shown = accepted(rich.view.state.doc);
  rich.setMarkdown(rich.getMarkdown());
  expect(accepted(rich.view.state.doc)).toEqual(shown);
});

it('has a line to type on in an empty column', () => {
  rich.setMarkdown('::::columns\n:::column\n:::\n:::column\nb\n:::\n::::');
  rich.view.dispatch(rich.view.state.tr.setSelection(TextSelection.create(rich.view.state.doc, 3)));
  type(rich.view, 'a');
  expect(rich.getMarkdown()).toBe('::::columns\n:::column\na\n:::\n:::column\nb\n:::\n::::');
});

it('saves a line break before the first word', () => {
  caretAfter('x', 'x');
  press(rich.view, 'Backspace');
  press(rich.view, 'Shift-Enter');
  type(rich.view, 'a');
  const shown = accepted(rich.view.state.doc);
  expect(rich.getMarkdown()).toBe('\\\na');
  rich.setMarkdown(rich.getMarkdown());
  expect(accepted(rich.view.state.doc)).toEqual(shown);
});

it('forgets the sort of a table when its column is pasted away', () => {
  rich.setMarkdown(':::table{sort=2 dir=desc}\n| a | b |\n|---|---|\n| 1 | 2 |\n:::');
  expect(rich.view.state.doc.firstChild.attrs.sort).toBe(2);
  const table = rich.view.state.doc.firstChild.firstChild;
  const narrow = table.type.create(null, table.content.content.map((row) => row.type.create(null, row.firstChild)));
  rich.view.dispatch(rich.view.state.tr.replaceWith(1, 1 + table.nodeSize, narrow));
  expect(rich.getMarkdown()).toMatch(/^:::table\n\| a \|/);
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

/** Nodes by name: `node('list_item', ...)`; a string is a text, `[text, mark, attrs]` one with a mark. */
function node(type, ...content) {
  const { nodes, marks } = rich.view.state.schema;
  const child = (c) => (typeof c === 'string' ? nodes.text.schema.text(c) : Array.isArray(c) ? nodes.text.schema.text(c[0], [marks[c[1]].create(c[2])]) : c);
  return nodes[type].createChecked(type === 'heading' ? { level: 2 } : null, content.map(child));
}
const p = (...content) => node('paragraph', ...content);
const item = (...content) => node('list_item', ...content);
const tight = (...content) => rich.view.state.schema.nodes.list_item.create({ spread: false }, content);
const image = () => rich.view.state.schema.nodes.image.create({ src: '/a.png', alt: 'i' });
const bare = 'https://x.io/ab';

it.each([
  ['a rule that starts an item', () => [node('bullet_list', item(p(), node('hr')))]],
  ['code that starts an item, before a layout block', () => [node('bullet_list', item(p(), node('code_block', 'x'))), node('layout_columns', node('layout_column', p('a')), node('layout_column', p('b')))]],
  ['an empty item in a list in an item', () => [node('bullet_list', item(p('a'), node('bullet_list', item(p()), item(p('b')))))]],
  ['a list in an item that starts at 2', () => [node('bullet_list', item(p('a'), rich.view.state.schema.nodes.ordered_list.create({ order: 2 }, item(p('b')))))]],
  ['a table after a list in an item', () => [node('bullet_list', item(p('a'), node('bullet_list', item(p('b'))), node('table', node('table_header_row', node('table_header', p('1'))), node('table_row', node('table_cell', p('2'))))))]],
  ['a table after a list in a tight item', () => [node('bullet_list', tight(p('a'), node('bullet_list', tight(p('b'))), node('table', node('table_header_row', node('table_header', p('1'))), node('table_row', node('table_cell', p('2'))))))]],
  ['a table after a quote in a tight item', () => [node('bullet_list', tight(p('a'), node('blockquote', p('b')), node('table', node('table_header_row', node('table_header', p('1'))), node('table_row', node('table_cell', p('2'))))))]],
  ['a paragraph after a quote in a tight item', () => [node('bullet_list', tight(p('a'), node('blockquote', p('b')), p('c')))]],
  ['a heading after HTML in an item', () => [node('bullet_list', item(p(['<b>', 'raw_html']), node('heading', 'h')))]],
  ['nested bullets with nothing in them', () => [node('bullet_list', item(p(), node('bullet_list', item(p(), node('bullet_list', item(p())))))), p('x')]],
  ['nested bullets with nothing in the first', () => [node('bullet_list', item(p(), node('bullet_list', item(p(), node('bullet_list', item(p()))), item(p('b')))))]],
  ['nested bullets with nothing in the innermost first', () => [node('bullet_list', item(p('z'))), p('y'), node('bullet_list', item(p(), node('bullet_list', item(p(), node('bullet_list', item(p()), item(p('b'))))))), p('x')]],
  ['code that starts an item right after a text', () => [node('bullet_list', tight(p('a'), node('bullet_list', tight(p(), node('code_block', 'x')))))]],
  ['an empty item in a quote in an item', () => [node('bullet_list', tight(p('a'), node('blockquote', node('ordered_list', item(p()))), node('bullet_list', item(p('b')))))]],
  ['an address after a letter, which is none', () => [p('OXI-12https://x.io/a', ['no', 'strike_through'])]],
  ['a `~` before a strikethrough', () => [p('~', ['gone', 'strike_through'])]],
  ['`~~` typed as text', () => [p('x~~s~~')]],
  ['`**` typed as text before a space in bold', () => [p(['b** c', 'strong'])]],
  ['a link whose address has a part in bold', () => [p([`${bare}c`, 'link', { href: '/p/k7m2qx9a' }])], (rich) => rich.run('bold')],
  ['an address right before a mark', () => [p(bare, ['b', 'strong'])]],
  ['the start of an address right before a link', () => [p('www.', ['x', 'link', { href: '/b' }])]],
  ['a no-break space after an address', () => [p(`${bare}\u00a0*x*`)]],
])('saves %s as it is', (_, build, change) => {
  rich.setMarkdown('');
  const { view } = rich;
  view.dispatch(view.state.tr.replaceWith(0, view.state.doc.content.size, build()));
  if (change) {
    view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, bare.length, bare.length + 2)));
    change(rich);
  }
  const shown = accepted(view.state.doc);
  rich.setMarkdown(rich.getMarkdown());
  expect(accepted(view.state.doc)).toEqual(shown);
});

it.each([['a', 'a', '- a\n\n  ---'], ['', null, '- ***']])('puts a rule in an item with the text %j', (text, at, expected) => {
  if (at) caretAfter(`- ${text}`, at);
  else {
    rich.setMarkdown('-');
    rich.view.dispatch(rich.view.state.tr.setSelection(TextSelection.create(rich.view.state.doc, 3)));
  }
  rich.run('rule');
  type(rich.view, 'b');
  expect(rich.getMarkdown().replace(/\n+ *b$/, '')).toBe(expected);
});

it('adds a table while every cell of one is selected', () => {
  rich.setMarkdown('| a |\n|---|\n| 1 |');
  const { view } = rich;
  view.dispatch(view.state.tr.setSelection(CellSelection.create(view.state.doc, 2, 9)));
  rich.run('table');
  expect(rich.getMarkdown()).toMatch(/^\| a \|\n\|---\|\n\| 1 \|\n\n(\|.*\n?){4}$/);
});

it('adds a table after the one the caret is in', () => {
  caretAfter('| one |\n|---|\n| 1 |', 'on');
  rich.run('table');
  expect(rich.getMarkdown()).toMatch(/^\| one \|\n\|---\|\n\| 1 \|\n\n(\|.*\n?){4}$/);
});

it.each([
  ['a link put into a tag', 'a <b>x</b>', 4, () => rich.setLink('https://x.io/a(b')],
  ['an address put into a tag', 'a <b>x</b>', 4, () => rich.setLink('mailto:ada@example.com')],
  ['Markdown typed into a tag', 'a <b>x</b>', 5, (view) => type(view, '[a](/b)')],
  ['a character code typed into a tag', 'a <b>x</b>', 5, (view) => type(view, '&amp;')],
])('saves %s as the text it is', (_, markdown, at, change) => {
  rich.setMarkdown(markdown);
  const { view } = rich;
  view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, at)));
  change(view);
  const shown = accepted(view.state.doc);
  rich.setMarkdown(rich.getMarkdown());
  expect(accepted(view.state.doc)).toEqual(shown);
});

it.each([
  ['<b class="x">', 'x', '<b class="xz">'],
  ['<b x=1 y>', 'x', '<b xz=1 y>'],
  ['</b >', 'b', '</bz >'],
  ['<br/>', 'br', '<brz/>'],
  ['<!-- a -->', 'a', '<!-- az -->'],
  ['<td>x</td>', 'x', '<td>xz</td>'],
  ['<div class="a">\n*x* & [y\n</div>', 'y', '<div class="a">\n*x* & [yz\n</div>'],
])('leaves %j HTML when it is edited', (html, at, expected) => {
  caretAfter(html, at);
  type(rich.view, 'z');
  expect(rich.getMarkdown()).toBe(expected);
});

it('deletes a selection of whole blocks on Enter', () => {
  rich.setMarkdown('::file[a]{ref=0197f0a2-1111-7abc-8def-0123456789ab}\n\n- 1. x');
  const { view } = rich;
  let from = null;
  view.state.doc.descendants((n, pos) => void (from === null && n.type.name === 'list_item' && (from = pos + 1)));
  view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, from + 1, view.state.doc.content.size - 5)));
  press(view, 'Enter');
  type(view, 'y');
  expect(rich.getMarkdown()).toBe('::file[a]{ref=0197f0a2-1111-7abc-8def-0123456789ab}\n\ny');
});

it.each([
  ['after a table, from a cell', '| one |\n|---|\n| 1 |', 'on', '| one |\n|---|\n| 1 |\n\n---\n\nb'],
  ['after a figure, from its caption', ':::figure\n![i](/a.png)\ncap\n:::', 'ca', ':::figure\n![i](/a.png)\ncap\n:::\n\n---\n\nb'],
  ['between the halves of a paragraph', 'one two', 'one', 'one\n\n---\n\nb\n\ntwo'],
])('puts a rule %s', (_, markdown, at, expected) => {
  caretAfter(markdown, at);
  rich.run('rule');
  type(rich.view, 'b');
  expect(rich.getMarkdown()).toBe(expected);
});

it('keeps a selected file card on Enter', () => {
  const card = '::file[a]{ref=0197f0a2-1111-7abc-8def-0123456789ab}';
  rich.setMarkdown(`${card}\n\n${card}`);
  const { view } = rich;
  view.dispatch(view.state.tr.setSelection(NodeSelection.create(view.state.doc, 0)));
  press(view, 'Enter');
  expect(rich.getMarkdown()).toBe(`${card}\n\n${card}`);
});

it('adds one line after a rule at the end', () => {
  caretAfter('one', 'one');
  rich.run('rule');
  expect(rich.view.state.doc.childCount).toBe(3);
});

it('puts a rule after a selected file card or rule', () => {
  const card = '::file[a]{ref=0197f0a2-1111-7abc-8def-0123456789ab}';
  for (const [markdown, expected] of [[card, `${card}\n\n---\n\nb`], [`---\n\n${FIGURE}`, `---\n\n---\n\nb\n\n${FIGURE}`]]) {
    rich.setMarkdown(markdown);
    const { view } = rich;
    view.dispatch(view.state.tr.setSelection(NodeSelection.create(view.state.doc, 0)));
    rich.run('rule');
    type(view, 'b');
    expect(rich.getMarkdown()).toBe(expected);
  }
});

it('puts a rule after a block selected in an item', () => {
  rich.setMarkdown('- a\n\n  ---\n- c');
  const { view } = rich;
  let at;
  view.state.doc.descendants((node, pos) => void (node.type.name === 'hr' && (at = pos)));
  view.dispatch(view.state.tr.setSelection(NodeSelection.create(view.state.doc, at)));
  rich.run('rule');
  type(view, 'b');
  expect(rich.getMarkdown()).toBe('- a\n\n  ---\n\n  ---\n\n  b\n- c');
});

it('goes on in a line of its own after a typed rule, not in the block below', () => {
  const card = '::file[a]{ref=0197f0a2-1111-7abc-8def-0123456789ab}';
  for (const [markdown, expected] of [[`x\n\n${card}`, `---\n\nb\n\n${card}`], ['x', '---\n\nb'], ['x\n\ny', '---\n\nb\n\ny'], ['> x', '> ---\n>\n> b'], ['- a\n\n  x\n- c', '- a\n\n  ---\n\n  b\n- c']]) {
    caretAfter(markdown, 'x');
    press(rich.view, 'Backspace');
    type(rich.view, '---');
    type(rich.view, 'b');
    expect(rich.getMarkdown()).toBe(expected);
  }
  rich.setMarkdown('');
  type(rich.view, '---');
  expect(rich.view.state.doc.childCount).toBe(2);
  // Before a text, it goes on in that.
  caretAfter('xy', 'x');
  press(rich.view, 'Backspace');
  type(rich.view, '---');
  type(rich.view, 'b');
  expect(rich.getMarkdown()).toBe('---\n\nby');
});

it('puts a rule in place of what is selected', () => {
  rich.setMarkdown('- one two');
  const { view } = rich;
  view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, 3, 10)));
  rich.run('rule');
  expect(rich.getMarkdown()).toBe('- ***');
});

it.each([
  ['a rule', '* a\n\n  ---'],
  ['bullets of two kinds', '- - * a\n    * b'],
  ['a second paragraph in a task', '- [ ] a\n\n  b'],
])('keeps the list when the text before it is deleted: %s', (_, markdown) => {
  caretAfter(markdown, 'a');
  press(rich.view, 'Backspace');
  const shown = accepted(rich.view.state.doc);
  rich.setMarkdown(rich.getMarkdown());
  expect(accepted(rich.view.state.doc)).toEqual(shown);
});

it('makes a task without a text an item', () => {
  caretAfter('- [ ] a', 'a');
  press(rich.view, 'Backspace');
  expect(rich.getMarkdown()).toBe('-');
});

it('keeps an image that is made code, and the `@` alone escaped', () => {
  rich.setMarkdown('');
  const { view } = rich;
  view.dispatch(view.state.tr.replaceWith(0, view.state.doc.content.size, [p('a', image(), 'b')]));
  view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, 1, 4)));
  rich.run('code');
  expect(rich.getMarkdown()).toBe('`a`![i](/a.png)`b`');
  rich.setMarkdown('\\@grace');
  view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, 1)));
  type(view, '\\@ada');
  expect(rich.getMarkdown()).toBe('\\@ada\\@grace');
  expect(view.dom.querySelectorAll('[data-escaped-at]')).toHaveLength(2);
});

it.each([
  ['<b><br>x</b>', 'https://example.com/a\n**x**'],
  ['<b>x<br></b>y', 'https://example.com/a **x**\ny'],
  ['<b>x<br>y</b>', 'https://example.com/a **x\ny**'],
])('keeps bold inside the lines it is on: %s', (html, expected) => {
  rich.setMarkdown('');
  type(rich.view, 'https://example.com/a ');
  paste(rich.view, { 'text/html': html });
  expect(rich.getMarkdown()).toBe(expected);
});

it('puts lines copied from a code editor into the one cell', () => {
  caretAfter(TABLE, '1');
  paste(rich.view, { 'text/plain': 'l1\n\nl2', 'text/html': '<b>l1</b>', 'vscode-editor-data': '{}' });
  expect(rich.getMarkdown()).toBe('| a | b |\n|---|---|\n| 1l1 l2 | 2 |');
});

it('writes no code for a space before a line break in a caption', () => {
  caretAfter(FIGURE, 'cap');
  type(rich.view, ' ');
  press(rich.view, 'Shift-Enter');
  type(rich.view, 'x');
  expect(rich.getMarkdown()).toBe(':::figure\n![i](/a.png)\ncap\nx\n:::');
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
