// SPDX-License-Identifier: MPL-2.0

// Changing the shape of a table. A GFM table is a header row and rows as wide
// as it, so the general commands of prosemirror-tables can leave one that
// cannot be written. These build the table anew, and keep the saved sort of
// a `:::table` around it on its column.
import { Selection } from '@milkdown/prose/state';
import { isInTable, selectedRect } from '@milkdown/prose/tables';

const cellsOf = (node) => Array.from({ length: node.childCount }, (_, i) => node.child(i));

/** The layout block around the table, if there is one. */
function blockAround($table) {
  return $table.parent.type.name === 'layout_table' ? $table.parent : null;
}

/** The sort of a block after `count` columns went at `at`. */
function movedSort(attrs, at, count) {
  if (attrs.sort === null || attrs.sort <= at) return attrs;
  if (attrs.sort <= at + count) return { sort: null, dir: 'asc', type: 'text' };
  return { ...attrs, sort: attrs.sort - count };
}

/** Put `rows` (arrays of cells, the first the header) in place of the table, with the caret in one cell. */
function rebuild(state, dispatch, rect, rows, caret, sort = (attrs) => attrs) {
  if (!dispatch) return true;
  const { table_header_row: headRow, table_row: bodyRow, table_header: head, table_cell: body } = state.schema.nodes;
  const from = rect.tableStart - 1;
  const nodes = rows.map((cells, y) => (y ? bodyRow : headRow).create(null, cells.map((cell) => (y ? body : head).create(cell.attrs, cell.content))));
  const table = rect.table.type.create(rect.table.attrs, nodes);
  const { tr } = state;
  tr.replaceWith(from, from + rect.table.nodeSize, table);
  const block = blockAround(state.doc.resolve(from));
  if (block) tr.setNodeMarkup(from - 1, null, sort(block.attrs));
  let at = from + 2;
  for (let y = 0; y < caret.row; y++) at += nodes[y].nodeSize;
  for (let x = 0; x < caret.column; x++) at += nodes[caret.row].child(x).nodeSize;
  dispatch(tr.setSelection(Selection.near(tr.doc.resolve(at + 1))).scrollIntoView());
  return true;
}

/** A command for the selected cells: `run(rect, rows, state, dispatch)`. */
const inTable = (run) => (state, dispatch) => {
  if (!isInTable(state)) return false;
  const rect = selectedRect(state);
  return run(rect, cellsOf(rect.table).map(cellsOf), state, dispatch);
};

const isEmpty = (cells) => cells.every((cell) => cell.textContent === '' && cell.content.content.every((block) => block.content.size <= 2));

const emptyLike = (cell) => cell.type.createAndFill(cell.attrs);

/** Remove the table and the layout block that is only there for it. */
export const deleteTable = inTable((rect, _, state, dispatch) => {
  if (!dispatch) return true;
  const { tr, doc, schema } = state;
  let $from = doc.resolve(rect.tableStart - 1);
  let node = rect.table;
  if (blockAround($from)) {
    node = $from.parent;
    $from = doc.resolve($from.before());
  }
  const { pos } = $from;
  if ($from.parent.childCount > 1) tr.delete(pos, pos + node.nodeSize);
  else tr.replaceWith(pos, pos + node.nodeSize, schema.nodes.paragraph.create());
  dispatch(tr.setSelection(Selection.near(tr.doc.resolve(Math.min(pos, tr.doc.content.size)))).scrollIntoView());
  return true;
});

/**
 * Remove the selected rows. Without its header, a table takes the next row for
 * one. The last row is emptied first, and then takes the table with it.
 */
export const deleteRow = inTable((rect, rows, state, dispatch) => {
  const left = [...rows.slice(0, rect.top), ...rows.slice(rect.bottom)];
  const nothingGoes = rows.slice(rect.top, rect.bottom).every(isEmpty) && (rect.top > 0 || left.every(isEmpty));
  if (!left.length || (left.length === 1 && nothingGoes)) return deleteTable(state, dispatch);
  if (left.length === 1) left.push(left[0].map(emptyLike));
  return rebuild(state, dispatch, rect, left, { row: Math.min(rect.top, left.length - 1), column: rect.left });
});

/** Remove the selected columns; the last one takes the table with it. */
export const deleteColumn = inTable((rect, rows, state, dispatch) => {
  const left = rows.map((cells) => [...cells.slice(0, rect.left), ...cells.slice(rect.right)]);
  if (!left[0].length) return deleteTable(state, dispatch);
  const caret = { row: rect.top, column: Math.min(rect.left, left[0].length - 1) };
  return rebuild(state, dispatch, rect, left, caret, (attrs) => movedSort(attrs, rect.left, rect.right - rect.left));
});

/**
 * Put `pasted` (rows of what is in a cell) into the table from the selected cell on, and
 * make it larger if they need it; or fill all selected cells with them.
 */
export const pasteCells = (pasted) =>
  inTable((rect, rows, state, dispatch) => {
    const fill = !!state.selection.$anchorCell;
    const bottom = fill ? rect.bottom : rect.top + pasted.length;
    const right = fill ? rect.right : rect.left + pasted[0].length;
    const width = Math.max(rows[0].length, right);
    const empty = (x) => rows[1][0].type.createAndFill({ alignment: rows[0][x]?.attrs.alignment ?? null });
    const all = Array.from({ length: Math.max(rows.length, bottom) }, (_, y) =>
      Array.from({ length: width }, (_, x) => {
        const cell = rows[y]?.[x] ?? empty(x);
        if (y < rect.top || y >= bottom || x < rect.left || x >= right) return cell;
        return cell.type.createAndFill(cell.attrs, pasted[(y - rect.top) % pasted.length][(x - rect.left) % pasted[0].length]);
      }),
    );
    return rebuild(state, dispatch, rect, all, { row: rect.top, column: rect.left });
  });

/** Add a column to the right of the selection. */
export const addColumnAfter = inTable((rect, rows, state, dispatch) => {
  const wider = rows.map((cells) => [...cells.slice(0, rect.right), cells[rect.right - 1].type.createAndFill({ alignment: null }), ...cells.slice(rect.right)]);
  return rebuild(state, dispatch, rect, wider, { row: rect.top, column: rect.right }, (attrs) => (attrs.sort > rect.right ? { ...attrs, sort: attrs.sort + 1 } : attrs));
});
