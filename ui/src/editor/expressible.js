// SPDX-License-Identifier: MPL-2.0

// Keeps the document to what Markdown can say. Whatever brings in something
// else (a paste, a command, a key), it is changed in the same step, so that
// people see at once what will be saved:
//   - a table cell and a heading of level 3 to 6 are one line;
//   - a line end in a text is a line break;
//   - only an `@` is an escaped `@`;
//   - a table has rows of the same width and no merged cells.
// randomEdits.test.js checks that what is on the screen is what is saved.
import { Fragment, Slice } from '@milkdown/prose/model';
import { Plugin, PluginKey } from '@milkdown/prose/state';
import { isInTable } from '@milkdown/prose/tables';
import { $prose } from '@milkdown/utils';
import { pasteCells } from './tableCommands.js';

const isCell = (node) => /^table_(?:cell|header)$/.test(node.type.name);
/** Whether what is typed or pasted at a selection must stay one text: in a cell or a caption. */
export function isWhole({ $from, $anchorCell }) {
  if ($anchorCell || $from.parent.type.name === 'layout_figure') return true;
  for (let depth = $from.depth; depth > 0; depth--) if ($from.node(depth).type.name.startsWith('table')) return true;
  return false;
}
const isBreak = (node) => node?.type.name === 'hardbreak';
const isRaw = (node) => node.marks.some((m) => m.type.name === 'raw_html');
const isBlank = (node) => node.isText && !node.text.trim();

const STYLES = ['strong', 'emphasis', 'strike_through'];

/** The content of a text block as it can be written, or null if it is that already. */
function writable(block, parent) {
  const { schema } = block.type;
  const oneLine = isCell(parent) || (block.type.name === 'heading' && block.attrs.level > 2);
  const out = [];
  let changed = false;
  // At the start, and after a break: another break needs its `\` to be one.
  let atStart = true;
  const add = (node) => {
    // Code is text only: a line break or image in it would be lost.
    if (!node.isText && node.marks.some((m) => m.type.name === 'inlineCode')) {
      changed = true;
      node = node.mark(node.marks.filter((m) => m.type.name !== 'inlineCode'));
    }
    if (isBreak(node) && oneLine) {
      changed = true;
      return out.push(schema.text(' ', node.marks));
    }
    if (isBreak(node) && atStart && !node.attrs.backslash) {
      changed = true;
      return out.push(node.type.create({ isInline: false, backslash: true }, null, node.marks));
    }
    atStart = isBreak(node) || (atStart && isBlank(node));
    out.push(node);
  };
  block.forEach((child, _, index) => {
    let node = child;
    if (isBreak(node)) {
      // Bold cannot start or end with a line break.
      const beside = [index - 1, index + 1].map((i) => block.maybeChild(i));
      node = node.mark(node.marks.filter((m) => !STYLES.includes(m.type.name) || beside.every((n) => n && m.isInSet(n.marks))));
      changed ||= node.marks.length < child.marks.length;
    }
    const at = node.marks.find((m) => m.type.name === 'escaped_at');
    if (at && node.text !== '@') {
      changed = true;
      for (const text of node.text.split(/(@)/)) if (text) add(schema.text(text, text === '@' ? node.marks : at.removeFromSet(node.marks)));
      return;
    }
    if (!node.isText || !node.text.includes('\n') || (isRaw(node) && !oneLine)) return add(node);
    changed = true;
    const marks = node.marks.filter((m) => m.type.name !== 'raw_html');
    node.text.split(/\r?\n/).forEach((line, i) => {
      if (i) add(schema.nodes.hardbreak.create());
      if (line) add(schema.text(line, marks));
    });
  });
  return changed ? Fragment.from(out) : null;
}

/** The content of a cell, as it can be written. */
const mapped = (cell) => Fragment.from(cell.content.content.map((block) => block.copy(writable(block, cell) ?? block.content)));

/** The table with a cell in every place of its grid, or null if it has that already. */
function squared(table) {
  const rows = [];
  let plain = true;
  table.forEach((row, _, y) => {
    rows[y] ??= [];
    let x = 0;
    row.forEach((cell) => {
      while (rows[y][x] !== undefined) x++;
      const { colspan, rowspan } = cell.attrs;
      if (colspan > 1 || rowspan > 1 || cell.attrs.alignment !== table.child(0).maybeChild(x)?.attrs.alignment) plain = false;
      for (let down = 0; down < rowspan && y + down < table.childCount; down++) {
        for (let over = 0; over < colspan; over++) (rows[y + down] ??= [])[x + over] = down || over ? null : cell;
      }
    });
  });
  const width = Math.max(1, ...rows.map((row) => row.length));
  if (plain && rows.length > 1 && rows.every((row) => row.length === width)) return null;
  const { table_header: head, table_cell: body, table_row: bodyRow } = table.type.schema.nodes;
  if (rows.length === 1) rows.push([]);
  const nodes = rows.map((row, y) => {
    const cells = Array.from({ length: width }, (_, x) => {
      const alignment = rows[0][x]?.attrs.alignment ?? null;
      const attrs = { alignment, colspan: 1, rowspan: 1 };
      return row[x] ? row[x].type.create(attrs, mapped(row[x])) : (y ? body : head).createAndFill(attrs);
    });
    return (table.maybeChild(y)?.type ?? bodyRow).create(null, cells);
  });
  return table.type.create(table.attrs, nodes);
}

/**
 * Pasted HTML whose tables have cells in every row, and a row below the first
 * (without, the parser leaves them out), and none of absurd width.
 */
function wholeRows(html) {
  if (!/<table/i.test(html)) return html;
  const { body } = new DOMParser().parseFromString(html, 'text/html');
  for (const table of body.querySelectorAll('table')) {
    for (const row of table.querySelectorAll('tr')) if (!row.cells.length) row.remove();
    // The DOM has a limit for this, the parser has none.
    for (const cell of table.querySelectorAll('[colspan]')) cell.setAttribute('colspan', Math.min(cell.colSpan || 1, 50));
    if (table.rows.length === 1) table.rows[0].after(table.ownerDocument.createElement('tr'));
    if (table.rows.length > 1 && !table.rows[1].cells.length) table.rows[1].insertCell();
  }
  return body.innerHTML;
}

/** The rows of cells that are all there is in a slice, or null. */
function rowsOf({ content }) {
  while (content.childCount === 1 && /^(?:layout_)?table$/.test(content.firstChild.type.name)) {
    const [node] = content.content;
    content = (node.type.name === 'table' && squared(node)?.content) || node.content;
  }
  const nodes = content.content;
  const isRows = nodes.length > 0 && nodes.every((node) => /^table_(?:header_)?row$/.test(node.type.name) && node.childCount === nodes[0].childCount && node.childCount);
  return isRows ? nodes.map((row) => row.content.content) : null;
}

/** What changed between two documents, in the later one, or null. */
function changedRange(before, after) {
  const from = before.content.findDiffStart(after.content);
  if (from === null) return null;
  return { from, to: Math.min(after.content.size, Math.max(from, before.content.findDiffEnd(after.content).b)) };
}

/**
 * Paste into a cell or caption, which is one text: the blocks of what is
 * pasted become its lines, and only cells go into cells of their own. False
 * where the selection is not in one.
 */
export function pasteWhole({ state, dispatch }, slice) {
  const { selection, schema, tr } = state;
  if (!isWhole(selection)) {
    // Ends in a table but starts before it: no paste into cells.
    if (!isInTable(state)) return false;
    dispatch(tr.replaceSelection(slice).scrollIntoView());
    return true;
  }
  const rows = selection.$from.parent.type.name !== 'layout_figure' && rowsOf(slice);
  if (rows) return pasteCells(rows)(state, dispatch);
  let inline = slice.content.firstChild?.isInline ? slice.content : null;
  slice.content.descendants((node) => {
    if (!node.isTextblock) return !node.isInline;
    inline = inline ? inline.addToEnd(schema.nodes.hardbreak.create()).append(node.content) : node.content;
    return false;
  });
  // A rule or a file: nothing that could stand here.
  if (!inline) return true;
  const { table_cell: cell, paragraph } = schema.nodes;
  if (selection.$anchorCell) return pasteCells([[cell.create(null, paragraph.create(null, inline))]])(state, dispatch);
  dispatch(tr.replaceSelection(new Slice(inline, 0, 0)).scrollIntoView().setMeta('paste', true).setMeta('uiEvent', 'paste'));
  return true;
}

const key = new PluginKey('EXPRESSIBLE');
export const expressible = $prose(
  () =>
    new Plugin({
      key,
      appendTransaction(_, before, state) {
        const range = before.doc !== state.doc && changedRange(before.doc, state.doc);
        if (!range) return null;
        const fixes = [];
        const attrs = [];
        state.doc.nodesBetween(range.from, range.to, (node, pos, parent) => {
          const sorted = node.type.name === 'layout_table' && node.attrs.sort;
          if (sorted && sorted > node.firstChild.firstChild.childCount) attrs.push([pos, { ...node.attrs, sort: null, dir: 'asc', type: 'text' }]);
          if (node.type.name === 'table') {
            const table = squared(node);
            if (table) fixes.push([pos, pos + node.nodeSize, table]);
            // Its cells are done with it.
            return !table;
          }
          if (!node.isTextblock) return true;
          const content = node.type.spec.code ? null : writable(node, parent);
          if (content) fixes.push([pos + 1, pos + 1 + node.content.size, content]);
          return false;
        });
        if (!fixes.length && !attrs.length) return null;
        const { tr } = state;
        for (const [pos, now] of attrs) tr.setNodeMarkup(pos, null, now);
        const { anchor, head } = state.selection;
        for (const [from, to, content] of fixes.reverse()) tr.replaceWith(from, to, content);
        // Breaks and spaces have the same size: a caret in the text stays where it was.
        if (state.selection.$cursor && tr.doc.content.size === state.doc.content.size) tr.setSelection(state.selection.constructor.create(tr.doc, anchor, head));
        return tr;
      },
      props: {
        transformPastedHTML: wholeRows,
      },
    }),
);
