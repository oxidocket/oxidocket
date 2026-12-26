// SPDX-License-Identifier: MPL-2.0

// What an edit may touch: its place, and nothing else (randomEdits.test.js).
// The place of a paste of cells is as many rows and columns as were copied.
import { isInTable, selectedRect } from '@milkdown/prose/tables';
import { accepted } from './accepted.js';

const show = (node) => JSON.stringify(accepted(node));

/** All that has something to lose, in order: texts, code, rules, files, images of figures. */
function pieces(doc) {
  const found = [];
  doc.descendants((node, pos) => {
    if (!node.isTextblock && !(node.isBlock && node.isAtom)) return true;
    if (node.content.size || node.isAtom || node.type.name !== 'paragraph') found.push({ from: pos, to: pos + node.nodeSize, text: show(node) });
    return false;
  });
  return found;
}

const tablesOf = (doc) => {
  const found = [];
  doc.descendants((node, pos) => void (node.type.name === 'table' && found.push({ node, from: pos, to: pos + node.nodeSize })));
  return found;
};
const gridOf = (table) => table.content.content.map((row) => row.content.content.map((cell) => show(cell.firstChild)));

/** How many rows and columns of cells `html` is, if it is a table: counted in the HTML, not by the editor. */
export function sizeOf(html = '') {
  const { body } = new DOMParser().parseFromString(html, 'text/html');
  const rows = [...(body.querySelector('table')?.rows ?? [])].filter((row) => row.cells.length);
  if (body.children.length !== 1 || !rows.length) return { rows: 1, columns: 1 };
  return { rows: rows.length, columns: Math.max(...rows.map((row) => [...row.cells].reduce((n, cell) => n + cell.colSpan, 0))) };
}

const IN_TABLE = new Set(['type', 'text', 'html', 'own', 'insert', 'link', 'task']);
const NEW_TABLE_SHAPE = new Set(['rowAfter', 'columnAfter', 'deleteRow', 'deleteColumn', 'deleteTable']);

/** What is not as it was before `from` or after `to`, but for `near` texts on each side. */
function outsideTexts(before, after, from, to, near) {
  const old = pieces(before);
  const now = pieces(after).map((piece) => piece.text);
  const above = old.filter((piece) => piece.to <= from).map((piece) => piece.text);
  const below = old.filter((piece) => piece.from >= to).map((piece) => piece.text);
  if (near) [above.pop(), below.shift()];
  if (above.length + below.length > now.length) return 'something is gone';
  const i = above.findIndex((text, n) => text !== now[n]);
  if (i >= 0) return `above: ${above[i]} is now ${now[i]}`;
  const j = below.reverse().findIndex((text, n) => text !== now.at(-1 - n));
  return j >= 0 ? `below: ${below[j]} is now ${now.at(-1 - j)}` : null;
}

/** What an edit changed outside its place, in words, or null. */
export function strayed({ kind, what, state, size }, doc) {
  const { selection } = state;
  const tables = tablesOf(state.doc);
  let from = selection.$from.depth ? selection.$from.before() : selection.from;
  let to = selection.$to.depth ? selection.$to.after() : selection.to;
  const at = tables.findIndex((table) => table.from < selection.from && selection.to < table.to);
  const reshapes = kind === 'action' && NEW_TABLE_SHAPE.has(what);
  if (at >= 0 && isInTable(state) && !reshapes) {
    // A paste at a caret goes on from there; all else stays in the selected cells.
    const rect = selectedRect(state);
    const grows = !selection.$anchorCell && size;
    const bottom = grows ? rect.top + size.rows : rect.bottom;
    const right = grows ? rect.left + size.columns : rect.right;
    // A text selected over several cells: all from the first to the last.
    const inText = !selection.$anchorCell && !selection.$from.sameParent(selection.$to);
    if (inText) return size?.rows * size?.columns > 1 || kind === 'action' ? outsideTexts(state.doc, doc, tables[at].from, tables[at].to, 0) : outsideTexts(state.doc, doc, from, to, 1);
    const before = gridOf(tables[at].node);
    const now = tablesOf(doc)[at];
    if (!now) return IN_TABLE.has(kind) ? 'the table is gone' : null;
    const after = gridOf(now.node);
    const empty = show(state.schema.nodes.paragraph.create());
    for (let y = 0; y < Math.max(before.length, after.length); y++) {
      for (let x = 0; x < Math.max(before[0].length, after[0].length); x++) {
        const isTarget = y >= rect.top && y < bottom && x >= rect.left && x < right;
        if (!isTarget && (after[y]?.[x] ?? empty) !== (before[y]?.[x] ?? empty)) return `cell ${y},${x}: ${before[y]?.[x]} is now ${after[y]?.[x]}`;
      }
    }
    if (after.length > Math.max(before.length, bottom) || after[0].length > Math.max(before[0].length, right)) return 'rows or columns nobody asked for';
  }
  // Outside of the table with the edit, or of the texts it is in.
  for (const table of tables) if (table.from < to && from < table.to) [from, to] = [Math.min(from, table.from), Math.max(to, table.to)];
  // Backspace and Delete take in what is beside.
  return outsideTexts(state.doc, doc, from, to, kind === 'key' && /Backspace|Delete/.test(what) ? 1 : 0);
}
