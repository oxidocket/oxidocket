// SPDX-License-Identifier: MPL-2.0

// Pictures, files and columns: putting them into the text and arranging them.
// All of it stays within the grammar of lib/layoutBlocks.js: figures, files
// and tables stand at the top level or in a column, columns at the top level.
import { Fragment } from '@milkdown/prose/model';
import { NodeSelection, Selection, TextSelection } from '@milkdown/prose/state';
import { fileIdIn } from '../lib/attachments.js';
import { LAYOUT_WIDTH } from '../lib/layoutBlocks.js';

const ARRANGED = { image: 'image', layout_figure: 'figure', layout_file: 'file' };

/** Where blocks can go at the selection: `tr` with the selection gone, and the position in it. */
export function placeForBlocks({ tr, schema }, type = schema.nodes.hr) {
  // A selected block stays as it is.
  const { node, to } = tr.selection;
  let at = to;
  if (!node?.isBlock) {
    const { from, empty } = tr.selection;
    const { $from } = tr.deleteSelection().selection;
    const left = tr.doc.resolve(tr.mapping.map(from, -1));
    const { parent, parentOffset } = $from;
    if (['paragraph', 'heading'].includes(parent.type.name) && !$from.node(-1).type.spec.tableRole && parentOffset < parent.content.size) tr.split($from.pos);
    // With all of a block deleted, the caret is in the next one: the block goes where the old one was.
    at = !empty && !left.depth ? left.pos : $from.depth ? tr.doc.resolve($from.pos).after() : $from.pos;
  }
  const canStand = ($at) => $at.parent.canReplaceWith($at.index(), $at.index(), type);
  while (!canStand(tr.doc.resolve(at))) at = tr.doc.resolve(at).after();
  return { tr, at };
}

/** Whether a layout block can stand where the selection is, and not only after the list, quote or table around it. */
function canStandHere({ selection, schema }) {
  const { $from, node } = selection;
  if (node?.isBlock) return $from.parent.canReplaceWith($from.index(), $from.index(), schema.nodes.layout_file);
  return $from.parent.type.name !== 'table' && $from.depth > 0 && $from.node(-1).canReplaceWith($from.index(-1), $from.index(-1), schema.nodes.layout_file);
}

/** Files as blocks: `{ src, name, isImage, ref }`. */
const asBlocks = (files, { nodes }) => files.map((f) => (f.isImage ? nodes.paragraph.create(null, nodes.image.create({ src: f.src, alt: '' })) : nodes.layout_file.create({ ref: f.ref, label: f.name, view: 'card', width: 100, align: 'center' })));

/** Put files between blocks at `at`, with the caret after them. */
export function insertFilesAt(files, at) {
  return ({ tr, schema, doc }, dispatch) => {
    const blocks = asBlocks(files, schema);
    if (at === doc.content.size) blocks.push(schema.nodes.paragraph.create());
    tr.insert(at, blocks);
    const end = tr.mapping.map(at);
    const caret = at === doc.content.size ? Selection.atEnd(tr.doc) : (Selection.findFrom(tr.doc.resolve(end), 1, true) ?? Selection.near(tr.doc.resolve(at), -1));
    dispatch(tr.setSelection(caret).scrollIntoView());
  };
}

/**
 * Put files at the selection: `{ src, name, isImage, ref }`. Each is a block of
 * its own where one can stand; in a list, quote or cell an image or a link.
 */
export function insertFiles(files) {
  return (state, dispatch) => {
    if (!files.length) return false;
    // Selected cells keep what is in them.
    if (state.selection.$headCell) state = state.apply(state.tr.setSelection(Selection.near(state.doc.resolve(state.selection.$headCell.pos + state.selection.$headCell.nodeAfter.nodeSize), -1)));
    const { schema, selection } = state;
    const { image, paragraph, layout_file: file } = schema.nodes;
    const inCaption = selection.$from.parent.type.name === 'layout_figure';
    if (!inCaption && !canStandHere(state) && selection.$from.parent.inlineContent) {
      const { tr } = state;
      const parts = files.flatMap((f, i) => [...(i ? [schema.text(' ')] : []), f.isImage ? image.create({ src: f.src, alt: '' }) : schema.text(f.name, [schema.marks.link.create({ href: f.src })])]);
      tr.replaceWith(selection.from, selection.to, Fragment.from(parts));
      // What is typed next is no part of the link.
      dispatch?.(tr.setSelection(TextSelection.create(tr.doc, tr.mapping.map(selection.to))).setStoredMarks([]).scrollIntoView());
      return true;
    }
    const blocks = asBlocks(files, schema);
    const { tr, at } = placeForBlocks(state, file);
    // In place of the empty line with the caret.
    const before = tr.doc.resolve(at).nodeBefore;
    const start = before?.type === paragraph && !before.content.size && !selection.node ? at - before.nodeSize : at;
    // A line to go on typing.
    const after = tr.doc.resolve(at).nodeAfter;
    if (after?.type !== paragraph) blocks.push(paragraph.create());
    tr.replaceWith(start, at, blocks);
    const end = start + blocks.reduce((sum, b) => sum + b.nodeSize, 0) - (after?.type === paragraph ? 0 : 2);
    dispatch?.(tr.setSelection(TextSelection.create(tr.doc, end + 1)).scrollIntoView());
    return true;
  };
}

/** Two columns to write in, with what is selected as a block in the first. */
export function insertColumns(state, dispatch) {
  const { layout_columns: columns, layout_column: column, paragraph } = state.schema.nodes;
  const { tr, at } = placeForBlocks(state, columns);
  const before = tr.doc.resolve(at).nodeBefore;
  const start = before?.type === paragraph && !before.content.size && !state.selection.node ? at - before.nodeSize : at;
  const isLast = at === tr.doc.content.size;
  const empty = () => column.create(null, paragraph.create());
  tr.replaceWith(start, at, [columns.create(null, [empty(), empty()]), ...(isLast ? [paragraph.create()] : [])]);
  dispatch?.(tr.setSelection(TextSelection.create(tr.doc, start + 3)).scrollIntoView());
  return true;
}

// ---- what is selected -----------------------------------------------------

/**
 * The picture or file that is selected, or whose caption has the caret:
 * `{ kind, pos, node, attrs, alone, inColumns, … }`, or null. `alone`: it can
 * be arranged; an image between words cannot.
 */
export function arrangedAt({ doc, selection, schema }) {
  const { $from, node } = selection;
  const figure = !node && $from.parent.type.name === 'layout_figure';
  const pos = figure ? $from.before() : selection.from;
  const block = figure ? $from.parent : node;
  const kind = ARRANGED[block?.type.name];
  if (!kind) return null;
  const $pos = doc.resolve(pos);
  // The block as its neighbors see it: for an image, its paragraph.
  const isInline = kind === 'image';
  const depth = isInline ? $pos.depth - 1 : $pos.depth;
  const holder = isInline ? $pos.parent : block;
  const parent = depth >= 0 ? $pos.node(depth) : null;
  const index = depth >= 0 ? $pos.index(depth) : 0;
  const isBlank = (n) => n === block || (n.isText && !n.text.trim());
  const alone = !!parent && (!isInline || (holder.type.name === 'paragraph' && holder.content.content.every(isBlank) && !block.marks.length && parent.canReplaceWith(index, index + 1, schema.nodes.layout_figure)));
  const from = isInline ? $pos.before() : pos;
  const column = parent?.type.name === 'layout_column' ? { index: $pos.index(depth - 1), columns: $pos.node(depth - 1), pos: $pos.before(depth - 1) } : null;
  const canPair = alone && !column && parent.type.name === 'doc';
  return { kind, pos, node: block, attrs: block.attrs, alone, from, to: from + holder.nodeSize, index, parent, column, canPair, hasCaption: kind === 'figure' && block.content.size > 0 };
}

/** What the controls beside the block need to know of it, as plain data. */
export function arrangementOf(state) {
  const at = arrangedAt(state);
  if (!at) return null;
  const { kind, attrs, alone, column, canPair, index, parent, pos } = at;
  const beside = canPair ? [parent.maybeChild(index + 1), index ? parent.child(index - 1) : null].map((n) => !!n && canJoin(n)) : [false, false];
  return {
    kind,
    pos,
    alone,
    file: kind === 'file' ? attrs.ref : fileIdIn(attrs.src),
    align: kind === 'image' ? null : attrs.align,
    width: kind === 'image' ? null : attrs.width,
    view: attrs.view ?? null,
    alt: attrs.alt ?? '',
    label: attrs.label ?? '',
    src: attrs.src ?? '',
    hasCaption: at.hasCaption,
    before: beside[1],
    after: beside[0],
    canMoveUp: alone && index > 0,
    canMoveDown: alone && index < parent.childCount - 1,
    columns: column ? { index: column.index, count: column.columns.childCount } : null,
  };
}
const canJoin = (node) => node.type.name !== 'layout_columns' || node.childCount < 4;

/** Select the block that starts at `pos`, or the image in it. */
export function selectBlock(tr, pos) {
  const node = tr.doc.nodeAt(pos);
  let at = pos;
  if (node.type.name === 'paragraph') node.forEach((child, offset) => child.type.name === 'image' && (at = pos + 1 + offset));
  return tr.setSelection(NodeSelection.create(tr.doc, at));
}

const command = (run) => (state, dispatch) => {
  const at = arrangedAt(state);
  if (!at) return false;
  const tr = run(at, state.tr, state);
  if (tr) dispatch?.(tr.scrollIntoView());
  return !!tr;
};
/** The same for what can only be done to a block of its own. */
const arrange = (run) => command((at, tr, state) => (at.alone ? run(at, tr, state) : null));

/** Turn an image into a figure, which has a place, a width and a caption. */
function toFigure({ kind, from, to, node }, tr, { schema }, attrs = {}) {
  if (kind !== 'image') return tr;
  const { src, alt, title } = node.attrs;
  return tr.replaceWith(from, to, schema.nodes.layout_figure.create({ align: 'center', width: 100, src, alt, title, ...attrs }));
}

/** Change `align`, `width`, `view`, `alt` or `label`. */
export const setBlock = (attrs) =>
  command((at, tr, state) => {
    const placed = 'align' in attrs || 'width' in attrs;
    if (at.kind === 'image' && placed) return at.alone ? selectBlock(toFigure(at, tr, state, attrs), at.from) : null;
    const inCaption = !state.selection.node;
    tr.setNodeMarkup(at.pos, null, { ...at.attrs, ...attrs }, at.node.marks);
    return inCaption ? tr : tr.setSelection(NodeSelection.create(tr.doc, at.pos));
  });

/** The nearest width that shows a picture of `natural` pixels without blowing it up, in a text `room` pixels wide. */
export const widthFor = (natural, room) => LAYOUT_WIDTH.find((w) => (w / 100) * room >= natural - 1) ?? 100;

/** Show a picture as large as it is, with the text around it as usual. Its caption, which only a figure has, goes below. */
export const naturalSize = arrange(({ kind, from, to, node }, tr, { schema }) => {
  if (kind !== 'figure') return null;
  const { src, alt, title } = node.attrs;
  const { paragraph, image } = schema.nodes;
  tr.replaceWith(from, to, [paragraph.create(null, image.create({ src, alt, title })), ...(node.content.size ? [paragraph.create(null, node.content)] : [])]);
  return selectBlock(tr, from);
});

/** Go to the caption, of a figure `width` wide if it has to become one. */
export const writeCaption = (width = 100) =>
  arrange((at, tr, state) => {
    if (at.kind === 'file') return null;
    toFigure(at, tr, state, { width });
    const node = tr.doc.nodeAt(at.from);
    return tr.setSelection(TextSelection.create(tr.doc, at.from + 1 + node.content.size));
  });

/** Remove the block, and the column that holds nothing else. */
export const removeBlock = command((at, tr, state) => {
  if (!at.alone) return tr.delete(at.pos, at.pos + at.node.nodeSize);
  if (at.column && at.parent.childCount === 1) return withoutColumn(at.column, tr, state);
  if (at.parent.childCount === 1) return tr.replaceWith(at.from, at.to, state.schema.nodes.paragraph.create());
  tr.delete(at.from, at.to);
  return tr.setSelection(Selection.near(tr.doc.resolve(Math.min(at.from, tr.doc.content.size))));
});

// ---- columns -------------------------------------------------------------------

const childrenOf = (node) => node.content.content;

/** Take one column out, with its text. The last one left is no column any more. */
function withoutColumn({ index, columns, pos }, tr) {
  const left = childrenOf(columns).filter((_, i) => i !== index);
  tr.replaceWith(pos, pos + columns.nodeSize, left.length > 1 ? columns.copy(Fragment.from(left)) : left[0].content);
  return tr.setSelection(Selection.near(tr.doc.resolve(pos + 1)));
}

/** Put the block beside the one after it (`1`) or before it (`-1`): in columns, or in one more of those there. */
export const beside = (dir) =>
  arrange((at, tr, { schema }) => {
    const other = at.canPair ? (dir > 0 ? at.parent.maybeChild(at.index + 1) : at.index ? at.parent.child(at.index - 1) : null) : null;
    if (!other || !canJoin(other)) return null;
    const { layout_columns: columns, layout_column: column } = schema.nodes;
    const own = column.create(null, at.parent.child(at.index));
    const others = other.type === columns ? childrenOf(other) : [column.create(null, other)];
    const row = columns.create(null, dir > 0 ? [own, ...others] : [...others, own]);
    const from = dir > 0 ? at.from : at.from - other.nodeSize;
    tr.replaceWith(from, from + at.to - at.from + other.nodeSize, row);
    return selectBlock(tr, dir > 0 ? from + 2 : from + row.nodeSize - 2 - (at.to - at.from));
  });

/** Move the block one column to the left or right, and what is there to its place. */
export const moveColumn = (dir) =>
  arrange(({ column, from }, tr) => {
    const to = column ? column.index + dir : -1;
    if (!column || to < 0 || to >= column.columns.childCount) return null;
    const all = childrenOf(column.columns);
    const start = (list, i) => column.pos + 1 + list.slice(0, i).reduce((sum, n) => sum + n.nodeSize, 0);
    const offset = from - start(all, column.index);
    const next = all.with(column.index, all[to]).with(to, all[column.index]);
    tr.replaceWith(column.pos, column.pos + column.columns.nodeSize, column.columns.copy(Fragment.from(next)));
    return selectBlock(tr, start(next, to) + offset);
  });

/** Everything in the columns one below the other again. */
export const stackColumns = (state, dispatch) => {
  const { $from } = state.selection;
  for (let depth = $from.depth; depth >= 0; depth--) {
    const node = $from.node(depth);
    if (node.type.name !== 'layout_columns') continue;
    const pos = $from.before(depth);
    const { tr } = state;
    // What the caret was in keeps it.
    const offset = state.selection.from - pos - 2 - 2 * $from.index(depth);
    const inside = childrenOf(node).flatMap((column) => childrenOf(column));
    tr.replaceWith(pos, pos + node.nodeSize, inside);
    const at = tr.doc.resolve(Math.min(pos + offset, tr.doc.content.size));
    dispatch?.(tr.setSelection(state.selection.node ? NodeSelection.create(tr.doc, at.pos) : Selection.near(at)).scrollIntoView());
    return true;
  }
  return false;
};

/** One more column to the right of the one with the selection. */
export const addColumn = (state, dispatch) => {
  const { $from } = state.selection;
  for (let depth = $from.depth; depth > 0; depth--) {
    if ($from.node(depth).type.name !== 'layout_column') continue;
    if ($from.node(depth - 1).childCount > 3) return false;
    const { tr, schema } = state;
    const at = $from.after(depth);
    tr.insert(at, schema.nodes.layout_column.create(null, schema.nodes.paragraph.create()));
    dispatch?.(tr.setSelection(TextSelection.create(tr.doc, at + 2)).scrollIntoView());
    return true;
  }
  return false;
};

/** Remove the column with the selection and all that is in it. */
export const deleteColumns = (state, dispatch) => {
  const { $from } = state.selection;
  for (let depth = $from.depth; depth > 0; depth--) {
    if ($from.node(depth).type.name !== 'layout_column') continue;
    dispatch?.(withoutColumn({ index: $from.index(depth - 1), columns: $from.node(depth - 1), pos: $from.before(depth - 1) }, state.tr).scrollIntoView());
    return true;
  }
  return false;
};

/** Change places with the block above (`-1`) or below (`1`). */
export const moveBlock = (dir) =>
  arrange(({ parent, index, from, to }, tr) => {
    const other = parent.maybeChild(index + dir);
    if (!other) return null;
    const own = parent.child(index);
    const start = dir > 0 ? from : from - other.nodeSize;
    tr.replaceWith(start, start + own.nodeSize + other.nodeSize, dir > 0 ? [other, own] : [own, other]);
    return selectBlock(tr, dir > 0 ? from + other.nodeSize : start);
  });

/** Whether the selection is in columns: how many there are, else 0. */
export function columnsAt({ selection: { $from } }) {
  for (let depth = $from.depth; depth >= 0; depth--) if ($from.node(depth).type.name === 'layout_columns') return $from.node(depth).childCount;
  return 0;
}

/** Remove every image, figure, card and link of the file `id`. */
export const removeFile = (id) => (state, dispatch) => {
  const { tr, doc, schema } = state;
  const found = [];
  doc.descendants((node, pos) => {
    const names = node.type.name === 'layout_file' ? node.attrs.ref === id : fileIdIn(node.attrs.src) === id;
    const link = node.marks.find((m) => m.type.name === 'link' && fileIdIn(m.attrs.href) === id);
    if (names || link) found.push([pos, node]);
    return !names;
  });
  for (const [pos, node] of found.reverse()) {
    const $pos = tr.doc.resolve(pos);
    const only = $pos.parent.childCount === 1;
    const caption = node.type.name === 'layout_figure' && node.content.size ? schema.nodes.paragraph.create(null, node.content) : null;
    // An image in a line of its own takes the line with it; a holder that must not be empty gets one.
    if (node.isInline && only && $pos.parent.type.name === 'paragraph' && $pos.node(-1).childCount > 1 && !$pos.node(-1).type.spec.tableRole && $pos.node(-1).type.name !== 'list_item') tr.delete($pos.before(), $pos.after());
    else if (!node.isInline && (caption || only)) tr.replaceWith(pos, pos + node.nodeSize, caption ?? schema.nodes.paragraph.create());
    else tr.delete(pos, pos + node.nodeSize);
  }
  if (found.length) dispatch?.(tr);
  return found.length > 0;
};
