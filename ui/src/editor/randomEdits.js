// SPDX-License-Identifier: MPL-2.0

// Random editing for randomEdits.test.js: documents with every kind of node,
// and everything a person can do to them.
import { NodeSelection, Selection, TextSelection } from '@milkdown/prose/state';
import { CellSelection } from '@milkdown/prose/tables';
import { random } from '../lib/generatedDocuments.js';
import { sizeOf } from './outside.js';

const REF = '0197f0a2-1111-7abc-8def-0123456789ab';
const INLINE = [
  'plain words', 'see https://example.com/a', 'www.x.org/a_b today', 'ada@example.com', '@ada and @bob_smith', '\\@grace', 'OXI-12', '[page](/p/k7m2qx9a)', '[t][r]', '*it*', '**bold** text', '~~gone~~', '`code`',
  '***both***', '[**b** link](https://x.io "T")', '![i](/a.png)', 'a <b>tag</b>', '2 * 3 < 4 & 5', 'snake_case', '\\*no\\*', '&amp;', '"q"', '1. x', '# y', '`a|b`', '<https://x.io/b>', 'é…', '**a**_b_',
];

/** The document of a seed. */
export function generateDocument(pick) {
  const one = (list) => list[pick(list.length)];
  const line = () => Array.from({ length: 1 + pick(3) }, () => one(INLINE)).join(' ');
  const cell = () => (pick(4) ? line().replace(/(?<!\\)\|/g, '\\|') : '');
  const indent = (text, first, rest = ' '.repeat(first.length)) => text.split('\n').map((l, i) => (i ? (l && rest + l) : first + l)).join('\n');
  const table = () => `| ${cell()} | ${cell()} | c |\n|---|:-:|--:|\n${Array.from({ length: 1 + pick(2) }, () => `| ${cell()} | ${cell()} | ${cell()} |`).join('\n')}`;
  const list = (deep) => {
    const mark = one(['- ', '* ', '1. ', '- [ ] ', '- [x] ']);
    return Array.from({ length: 1 + pick(3) }, (_, i) => {
      const lead = mark === '1. ' ? `${i + 1}. ` : mark;
      const more = deep > 0 && !pick(3) ? `\n${pick(2) ? '\n' : ''}${pick(3) ? list(deep - 1) : block(deep - 1)}` : '';
      return indent(line() + more, lead, ' '.repeat(mark === '1. ' ? 3 : 2));
    }).join(pick(4) ? '\n' : '\n\n');
  };
  const figure = () => `:::figure${one(['', '{align=right width=50}'])}\n![i](/a.png)\n${pick(3) ? `${line()}\n` : ''}:::`;
  const block = (deep) =>
    [
      line,
      line,
      () => `${line()}${one(['\n', '  \n', '\\\n'])}${line()}`,
      () => `${one(['#', '##', '###'])} ${line()}`,
      () => list(deep),
      () => list(deep),
      () => indent(deep > 0 ? `${block(deep - 1)}\n\n${block(deep - 1)}` : line(), '> ', '> ').replace(/\n(?=\n)/g, '\n>'),
      () => '```js\nconst a = 1;\n\nb @ada\n```',
      () => '---',
      table,
    ][pick(10)]();
  const layout = () => [figure, figure, () => `::file[a [b\\].pdf]{ref=${REF}}`.replace('[b', '\\[b'), () => `:::table{sort=2 dir=desc}\n${table()}\n:::`][pick(4)]();
  const columns = () => `::::columns\n${Array.from({ length: 2 + pick(2) }, () => `:::column\n${pick(5) ? `${pick(4) ? block(1) : layout()}\n` : ''}:::`).join('\n')}\n::::`;
  return `${Array.from({ length: 1 + pick(3) }, () => (pick(4) ? block(2) : pick(3) ? layout() : columns())).join('\n\n')}\n\n[r]: /p/q2w3r4t5`;
}

const TYPED = [
  ' ', 'a', 'word', ' word ', '.', '*', '_', '`', '**b** ', '*i* ', '~~s~~ ', '`c` ', '# ', '## ', '- ', '1. ', '> ', '[ ] ', '[x] ', '```', '--- ', '|2x2| ', '@ada ', '\\@ada', ' https://example.com/a ', ' www.x.org', '(ada@example.com) ', '<', '<b>', '\\', '|', '[', ']', '[a](/b)', '![', ':::', '::::columns', '1.', '+', '#', '=', '-', '&amp;', '&', '~', '!', '[r]', '  ', '\u00a0',
];
const PASTED = [
  'word', ' word ', 'l1\nl2', 'l1\n\nl2', 'l1\n\n\n', '- a\n- b', '1. a\n\n   b', '- [x] done\n- [ ] open', '# h\n\ntext', '> q\n> r', '```\ncode\n\nmore\n```', '| a | b |\n|---|---|\n| 1 | 2 |', '---', '![i](/b.png)', 'https://example.com/z', '**b**', 'a\\\nb', 'a  \nb', ':::figure\n![i](/a.png)\ncap\n:::',
  '::::columns\n:::column\na\n:::\n:::column\nb\n:::\n::::', '<b>x</b>', '\tcode', 'a\tb\nc\td', '[a][b]\n\n[b]: /p/k7m2qx9a', '',
];
const HTML = [
  'l1<br>l2', '<p>l1</p><p>l2</p>', '<p>a<br><br>b</p>', '<br>', '<b>b</b> <i>i</i>', '<ul><li>a</li><li>b<ul><li>c</li></ul></li></ul>', '<ol start="3"><li>a</li></ol>', '<h1>h</h1><p>t</p>', '<h4>a<br>b</h4>', '<table><tr><td>1</td><td>2</td></tr><tr><td>3</td></tr></table>', '<table><tr><td>one</td></tr></table>', '<table><tr><td>1</td><td>2</td></tr></table>', '<table><tr><th>1</th></tr><tr><td></td></tr></table>', '<table><tr><th>1<br>x</th></tr><tr><td><p>a</p><p>b</p></td></tr></table>', '<table><tr><td colspan="2">w</td></tr><tr><td>1</td><td rowspan="2">2</td></tr><tr><td>3</td></tr></table>',
  '<table><tr><td><ul><li>a</li></ul></td><td><pre>x\ny</pre></td></tr></table>', '<pre>a\n\nb</pre>', '<blockquote><p>q</p></blockquote>', '<a href="https://x.io/?a=1&amp;b=(2)">l</a>', '<a href="javascript:alert(1)">bad</a>', '<img src="/b.png" alt="a] b">', '<img src="/b c.png" alt="x\ny" title="a &quot;b&quot;">', '<code>a`b</code>', '<code> a </code>', '<b> x </b>y', 'a<b>b</b>c', '<b><br>x</b>', '<i>x<br></i>y',
  '<h2></h2>', '<li>x</li>', '<div>a</div><div>b</div>', '<p>&nbsp;</p>', '<p>a</p><hr><p>b</p>', '<a href="/p/k7m2qx9a"><img src="/b.png"></a>', '<b>a<a href="/b">c</a></b>', '<del>a <code>c</code></del>', '<span data-raw-html>&lt;b&gt;</span>', '<span data-escaped-at>@</span>ada',
];
const ACTIONS = ['bold', 'italic', 'strike', 'code', 'bullets', 'numbers', 'tasks', 'quote', 'codeblock', 'rule', 'text', 'h1', 'h2', 'h3', 'table', 'rowAfter', 'columnAfter', 'deleteRow', 'deleteColumn', 'deleteTable', 'sortAsc', 'sortDesc', 'sortOff', 'asText', 'asNumber', 'asDate', 'columns', 'addColumn', 'deleteColumns', 'stackColumns'];
/** For a picture or file; they do nothing elsewhere, so one is selected first. */
const ARRANGE = [['set', { align: 'left' }], ['set', { align: 'full' }], ['set', { align: 'center' }], ['set', { width: 50 }], ['set', { width: 100 }], ['set', { view: 'preview' }], ['set', { alt: 'What [it] *shows*' }], ['set', { alt: '' }], ['naturalSize'], ['caption', 33], ['besideNext'], ['besidePrevious'], ['columnLeft'], ['columnRight'], ['moveUp'], ['moveDown'], ['removeBlock']];
const FILES = [
  { id: '0197f0a2-1111-4abc-8def-0123456789ab', name: 'a.png', isImage: true },
  { id: '0197f0a2-2222-4abc-8def-0123456789ab', name: 'r [1]_2|*x*.pdf', isImage: false },
];
const KEYS = ['Enter', 'Enter', 'Enter', 'Shift-Enter', 'Shift-Enter', 'Backspace', 'Backspace', 'Backspace', 'Delete', 'Delete', 'Tab', 'Shift-Tab', 'Mod-Enter', 'Mod-]', 'Mod-[', 'Mod-z', 'Mod-y', 'Mod-Alt-4', 'Mod-Alt-6'];
const LINKS = ['https://example.com/a', '/p/k7m2qx9a', 'mailto:ada@example.com', 'https://x.io/a(b', 'https://x.io/a b', ''];

/** Select a picture or file, if there is one. */
function selectArranged(view, pick) {
  const found = [];
  view.state.doc.descendants((node, pos) => void (/^(image|layout_figure|layout_file)$/.test(node.type.name) && found.push(pos)));
  if (found.length) view.dispatch(view.state.tr.setSelection(NodeSelection.create(view.state.doc, found[pick(found.length)])));
}

/** Put the selection somewhere: a caret (often at an end), a range, a node, cells. */
function select(view, pick) {
  const { doc } = view.state;
  const blocks = [];
  const nodes = [];
  const cells = [];
  doc.descendants((node, pos) => {
    if (node.isTextblock) blocks.push([pos + 1, node.content.size]);
    if (NodeSelection.isSelectable(node) && !node.isText) nodes.push(pos);
    if (/^table_(cell|header)$/.test(node.type.name)) cells.push(pos);
  });
  const place = () => {
    if (!blocks.length) return 0;
    const [start, size] = blocks[pick(blocks.length)];
    return start + [0, size, size, pick(size + 1)][pick(4)];
  };
  let selection;
  const how = pick(12);
  if (how < 7 || !blocks.length) selection = blocks.length ? TextSelection.create(doc, place()) : Selection.atStart(doc);
  else if (how < 10) selection = TextSelection.between(doc.resolve(place()), doc.resolve(place()));
  else if (how === 10 && nodes.length) selection = NodeSelection.create(doc, nodes[pick(nodes.length)]);
  else if (cells.length) {
    const from = pick(cells.length);
    const table = (pos) => doc.resolve(pos).start(-1);
    const mates = cells.filter((pos) => table(pos) === table(cells[from]));
    selection = CellSelection.create(doc, cells[from], mates[pick(mates.length)]);
  } else selection = TextSelection.create(doc, place());
  view.dispatch(view.state.tr.setSelection(selection));
}

const MOD = { Shift: 'shiftKey', Alt: 'altKey', Mod: /Mac/.test(navigator.platform) ? 'metaKey' : 'ctrlKey' };
const CODES = { Enter: 13, Backspace: 8, Delete: 46, Tab: 9 };
/** A key as the browser sends it, and what the browser does with it when the editor does not. */
export function press(view, name) {
  const parts = name.split('-');
  const key = parts.pop();
  const event = new KeyboardEvent('keydown', { key, keyCode: CODES[key] ?? key.toUpperCase().charCodeAt(0), bubbles: true, cancelable: true, ...Object.fromEntries(parts.map((p) => [MOD[p], true])) });
  if (view.someProp('handleKeyDown', (f) => f(view, event))) return;
  const { state } = view;
  const { selection } = state;
  if (key !== 'Backspace' && key !== 'Delete') return;
  if (!selection.empty) return view.dispatch(state.tr.deleteSelection());
  const { $from } = selection;
  const node = key === 'Delete' ? $from.nodeAfter : $from.nodeBefore;
  if (!node || !$from.parent.isTextblock) return;
  const size = node.isText ? 1 : node.nodeSize;
  view.dispatch(key === 'Delete' ? state.tr.delete($from.pos, $from.pos + size) : state.tr.delete($from.pos - size, $from.pos));
}

/** Text as typed: character by character, through the input rules. */
export function type(view, text) {
  for (const c of text) {
    const { from, to } = view.state.selection;
    const insert = () => view.state.tr.insertText(c, from, to);
    if (!view.someProp('handleTextInput', (f) => f(view, from, to, c, insert))) view.dispatch(insert().scrollIntoView());
  }
}

export function paste(view, data) {
  const event = new Event('paste', { bubbles: true, cancelable: true });
  event.clipboardData = { getData: (kind) => data[kind] ?? '', files: [], types: Object.keys(data) };
  view.dom.dispatchEvent(event);
}

/** The size of a Markdown table without its delimiter row. */
function markdownSize(text) {
  const rows = text.split('\n');
  return text.startsWith('|') ? { rows: rows.length - 1, columns: rows[0].split('|').length - 2 } : { rows: 1, columns: 1 };
}

/** One random edit, noted in `done` in words. `ready` gets what is about to be done, once the selection is where it will be. */
export function edit(rich, pick, clipboard, done, ready = () => {}) {
  const { view } = rich;
  const one = (list) => list[pick(list.length)];
  if (pick(4)) select(view, pick);
  const run = {
    type: () => one(TYPED),
    key: () => one(KEYS),
    action: () => one(ACTIONS),
    arrange: () => one(ARRANGE),
    files: () => one([[FILES[0]], [FILES[1]], FILES]),
    remove: () => one(FILES).id,
    text: () => one(PASTED),
    html: () => one(HTML),
    link: () => one(LINKS),
    copy: () => '',
    own: () => '',
    insert: () => one(['x', 'a\nb', ' @ada ', 'https://x.io/q ']),
    task: () => '',
  };
  const kind = one(['type', 'type', 'type', 'key', 'key', 'key', 'action', 'action', 'text', 'html', 'link', 'copy', 'own', 'own', 'insert', 'task', 'arrange', 'arrange', 'files', 'remove']);
  if (kind === 'arrange') selectArranged(view, pick);
  const what = run[kind]();
  const { from, to } = view.state.selection;
  done.push(`${kind} ${JSON.stringify(what)} @${from}-${to}${view.state.selection.$anchorCell ? ' cells' : view.state.selection.node ? ' node' : ''}`);
  const boxes = kind === 'task' ? view.dom.querySelectorAll('input[type=checkbox]') : [];
  const box = boxes.length ? boxes[pick(boxes.length)] : null;
  const start = (size) => ready({ kind, what, size, state: view.state, box: box && view.posAtDOM(box, 0) });
  if (kind === 'copy') {
    if (view.state.selection.empty) select(view, pick);
    start();
    const { dom, text } = view.serializeForClipboard(view.state.selection.content());
    clipboard.data = { 'text/html': dom.innerHTML, 'text/plain': text };
    if (pick(2)) view.dispatch(view.state.tr.deleteSelection());
    return;
  }
  start(kind === 'html' ? sizeOf(what) : kind === 'own' ? sizeOf(clipboard.data?.['text/html']) : kind === 'text' ? markdownSize(what) : { rows: 1, columns: 1 });
  if (kind === 'type') type(view, what);
  else if (kind === 'key') press(view, what);
  else if (kind === 'action') rich.run(what);
  else if (kind === 'arrange') rich.run(...what);
  else if (kind === 'files') rich.insertFiles(what);
  else if (kind === 'remove') pick(4) || rich.removeFile(what);
  else if (kind === 'text') paste(view, { 'text/plain': what });
  else if (kind === 'html') paste(view, { 'text/html': what, 'text/plain': '?' });
  else if (kind === 'link') rich.setLink(what);
  else if (kind === 'insert') rich.insertText(what);
  else if (kind === 'own') {
    if (clipboard.data) paste(view, clipboard.data);
  } else box?.click();
}
export { random };
