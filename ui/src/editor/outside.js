// SPDX-License-Identifier: MPL-2.0

// What an edit may touch: its place, and nothing else (randomEdits.test.js).
// The place of a paste of cells is as many rows and columns as were copied.
import { isInTable, selectedRect } from '@milkdown/prose/tables';
import { Transform } from '@milkdown/prose/transform';
import { parseDocument } from '../lib/parseHtml.js';
import { accepted } from './accepted.js';

const show = (node) => JSON.stringify(accepted(node));

/** The lists and items around a position, from the outside in. */
function around(doc, pos) {
  const $pos = doc.resolve(pos);
  const found = { lists: [], items: [] };
  for (let depth = 1; depth <= $pos.depth; depth++) {
    const { name } = $pos.node(depth).type;
    const kind = /_list$/.test(name) ? found.lists : name === 'list_item' ? found.items : null;
    kind?.push({ from: $pos.before(depth), to: $pos.after(depth) });
  }
  return found;
}

/** What the blocks around a text say about it: the kind of its list, the box of its task, the saved sort of its table. */
function settings(doc, pos) {
  const $pos = doc.resolve(pos);
  const said = {};
  for (let depth = $pos.depth; depth > 0; depth--) {
    const { type, attrs } = $pos.node(depth);
    if (type.name === 'list_item' && !said.list) said.checked = attrs.checked;
    if (/_list$/.test(type.name)) said.list ??= type.name;
    if (type.name === 'layout_table') said.sort = [attrs.sort, attrs.dir, attrs.type];
  }
  return said;
}

/** All that has something to lose, in order: texts, code, rules, files, images of figures, with their settings. */
function pieces(doc) {
  const found = [];
  doc.descendants((node, pos) => {
    if (!node.isTextblock && !(node.isBlock && node.isAtom)) return true;
    if (node.content.size || node.isAtom || node.type.name !== 'paragraph') found.push({ from: pos, to: pos + node.nodeSize, text: show(node), ...settings(doc, pos) });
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
  const { body } = parseDocument(html);
  const rows = [...(body.querySelector('table')?.rows ?? [])].filter((row) => row.cells.length);
  if (body.children.length !== 1 || !rows.length) return { rows: 1, columns: 1 };
  return { rows: rows.length, columns: Math.max(...rows.map((row) => [...row.cells].reduce((n, cell) => n + cell.colSpan, 0))) };
}

const IN_TABLE = new Set(['type', 'text', 'html', 'own', 'insert', 'link', 'task']);
// What gives several items another list, or none.
const RELISTS = new Set(['bullets', 'numbers', 'tasks', 'Mod-[', 'Shift-Tab']);
const NEW_TABLE_SHAPE = new Set(['rowAfter', 'columnAfter', 'deleteRow', 'deleteColumn', 'deleteTable']);

/**
 * What is not as it was before `from` or after `to`, but for `near` texts on each side.
 * An edit in a list may give all of the list another kind, and its own item
 * another box; with `boxes`, all of them.
 */
function outsideTexts(before, after, from, to, near, boxes = false) {
  const old = pieces(before);
  const ends = [around(before, from), around(before, to)];
  const lists = ends.flatMap((end) => end.lists.slice(0, 1));
  const items = ends.flatMap((end) => end.items.slice(-1));
  const isIn = (places, piece) => places.some((place) => place.from < piece.from && piece.from < place.to);
  const now = pieces(after);
  const above = old.filter((piece) => piece.to <= from);
  const below = old.filter((piece) => piece.from >= to);
  const same = (a, b) => {
    return a.text === b.text && String(a.sort) === String(b.sort) && (isIn(lists, a) || a.list === b.list) && (isIn(boxes ? lists : items, a) || (a.checked ?? null) === (b.checked ?? null));
  };
  const say = ({ text, list, checked, sort }) => `${text} ${JSON.stringify({ list, checked, sort })}`;
  // What is taken in from beside comes into the list at the caret, with the rest of its own.
  if (near) for (const piece of [above.pop(), below.shift()]) if (piece) lists.push(...around(before, piece.from).lists.slice(0, 1));
  if (above.length + below.length > now.length) return 'something is gone';
  const i = above.findIndex((piece, n) => !same(piece, now[n]));
  if (i >= 0) return `above: ${say(above[i])} is now ${say(now[i])}`;
  const j = below.reverse().findIndex((piece, n) => !same(piece, now.at(-1 - n)));
  return j >= 0 ? `below: ${say(below[j])} is now ${say(now.at(-1 - j))}` : null;
}

/** A click on the box at `box` ticks or clears it, and changes nothing else. */
function ticked(before, after, box) {
  if (box === null) return before.eq(after) ? null : 'something changed without a box';
  const $box = before.resolve(box);
  let depth = $box.depth;
  while (depth && $box.node(depth).type.name !== 'list_item') depth--;
  const at = depth ? $box.before(depth) : box;
  const expected = new Transform(before).setNodeAttribute(at, 'checked', !before.nodeAt(at).attrs.checked).doc;
  return show(expected) === show(after) ? null : `${show(after)} after a click on the box at ${at}`;
}

/** The first of `old` that is not in `now`, in the same order; null if all are. */
function missing(old, now, inLists = true) {
  let at = 0;
  for (const piece of old) {
    at = now.findIndex((n, i) => i >= at && n.text === piece.text && (!inLists || (n.list === piece.list && (n.checked ?? null) === (piece.checked ?? null)))) + 1;
    if (!at) return `not there any more, or not in this order: ${piece.text}`;
  }
  return null;
}
const inOrder = (list) => list.map((piece) => piece.text).sort().join('\n');

/** Edits that put, move or remove whole blocks: what may change is known by what it is, not where. */
const BLOCK_EDITS = {
  /** Adds the files, and may divide the text they come into. */
  files({ what, from, to, old, now }) {
    if (now.length > old.length + what.length + 1) return 'more than the files was added';
    // Lists at the ends of what they replace become one.
    return missing(old.filter((piece) => piece.to <= from || piece.from >= to), now, false);
  },
  remove: ({ what, old, now }) => missing(old.filter((piece) => !piece.text.includes(what)), now),
  arrange({ what: [action], from, to, old, now }) {
    if (!/^(?:move|beside|column)/.test(action)) return undefined;
    if (inOrder(old) !== inOrder(now)) return 'not the same blocks';
    // Moved to another column, all that is in both changes places.
    return /^column/.test(action) ? null : missing(old.filter((piece) => piece.to <= from || piece.from >= to), now);
  },
  action({ what, state, old, now }) {
    if (what !== 'deleteColumns') return undefined;
    const { $from } = state.selection;
    let depth = $from.depth;
    while (depth && $from.node(depth).type.name !== 'layout_column') depth--;
    const gone = depth ? [$from.before(depth), $from.after(depth)] : [0, 0];
    const left = old.filter((piece) => piece.to <= gone[0] || piece.from >= gone[1]);
    return left.length === now.length ? missing(left, now) : `${left.length} blocks should be left, not ${now.length}`;
  },
};

/** What an edit changed outside its place, in words, or null. */
export function strayed({ kind, what, state, size, box }, doc) {
  const { selection } = state;
  if (kind === 'task') return ticked(state.doc, doc, box);
  const place = { from: selection.$from.depth ? selection.$from.before() : selection.from, to: selection.$to.depth ? selection.$to.after() : selection.to };
  const judged = BLOCK_EDITS[kind]?.({ what, state, ...place, old: pieces(state.doc), now: pieces(doc) });
  if (judged !== undefined) return judged;
  const tables = tablesOf(state.doc);
  let { from, to } = place;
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
  return outsideTexts(state.doc, doc, from, to, kind === 'key' && /Backspace|Delete/.test(what) ? 1 : 0, RELISTS.has(what));
}
