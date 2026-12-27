// SPDX-License-Identifier: MPL-2.0

// Where pictures, files and other blocks go that are dropped into the text:
// between two blocks, at the edge that is nearer, and never into a word. The
// line that is shown while they are dragged says the same.
import { dropCursor } from '@milkdown/prose/dropcursor';
import { Fragment } from '@milkdown/prose/model';
import { NodeSelection, Plugin, PluginKey } from '@milkdown/prose/state';
import { arrangedAt, selectBlock } from './blockCommands.js';

/** What stands for files whose kind is not known yet: a place for a card has room for a picture, too. */
const anyFile = ({ nodes }) => Fragment.from(nodes.layout_file.create());

/** The blocks in what is dragged, a line for each picture; null if it is words. */
function blocksIn({ content, openStart, openEnd }, { nodes }) {
  if (!openStart && !openEnd && content.firstChild?.isBlock) return content;
  const pictures = [];
  let isOther = false;
  content.descendants((node) => {
    if (node.type === nodes.image) pictures.push(nodes.paragraph.create(null, node));
    else if (node.isLeaf && !(node.isText && !node.text.trim())) isOther = true;
  });
  return pictures.length && !isOther ? Fragment.from(pictures) : null;
}

/** The place between blocks where `blocks` can stand that is nearest to a point of the window, or null. */
function placeAt(view, { left, top }, blocks) {
  const hit = view.posAtCoords({ left, top });
  if (!hit) return null;
  const { doc } = view.state;
  const fits = ($at) => $at.parent.canReplace($at.index(), $at.index(), blocks);
  const $hit = doc.resolve(hit.pos);
  // The block under the pointer, then those around it.
  const around = Array.from({ length: $hit.depth }, (_, i) => $hit.before($hit.depth - i));
  if (hit.inside >= 0 && doc.nodeAt(hit.inside)?.isBlock && !around.includes(hit.inside)) around.unshift(hit.inside);
  for (const pos of around) {
    const node = doc.nodeAt(pos);
    const box = view.nodeDOM(pos)?.getBoundingClientRect();
    const isAbove = !box || top < (box.top + box.bottom) / 2 || (node.isTextblock && !node.childCount);
    const edges = [pos, pos + node.nodeSize];
    const place = (isAbove ? edges : edges.reverse()).find((at) => fits(doc.resolve(at)));
    if (place !== undefined) return place;
  }
  return !$hit.depth && fits($hit) ? hit.pos : null;
}

/** Put `blocks` at `at`, and take what was moved from where it was: `from` is its selection, or null for a copy. */
function put(state, at, blocks, from) {
  const { tr, schema } = state;
  if (from) {
    const block = arrangedAt(from.node ? state.apply(state.tr.setSelection(from)) : state);
    const [start, end] = block?.alone ? [block.from, block.to] : [from.from, from.to];
    // It is there already.
    if (at >= start && at <= end) return tr.setSelection(from);
    const $start = tr.doc.resolve(start);
    if (!$start.parent.inlineContent && $start.parent.childCount === 1) tr.replaceWith(start, end, schema.nodes.paragraph.create());
    else tr.delete(start, end);
  }
  const place = tr.mapping.map(at);
  tr.insert(place, blocks);
  return blocks.childCount === 1 && NodeSelection.isSelectable(blocks.firstChild) ? selectBlock(tr, place) : tr;
}

/** Drop pictures and blocks between blocks. Words go where ProseMirror puts them. */
export function handleDrop(view, e, slice, isMove) {
  const blocks = blocksIn(slice, view.state.schema);
  const at = blocks && placeAt(view, { left: e.clientX, top: e.clientY }, blocks);
  if (at === null) return false;
  const from = isMove ? (view.dragging?.node ?? view.state.selection) : null;
  view.dispatch(put(view.state, at, blocks, from).setMeta('uiEvent', 'drop').scrollIntoView());
  view.focus();
  return true;
}

/** Places for files that are looked at before they are in the text. They move with the text around them. @type {PluginKey<Map<object, number>>} */
const held = new PluginKey('HELD_PLACES');
const heldPlaces = new Plugin({
  key: held,
  state: {
    init: () => new Map(),
    apply(tr, places) {
      const { hold, drop } = tr.getMeta(held) ?? {};
      if (!hold && !drop && !(places.size && tr.docChanged)) return places;
      const next = new Map([...places].filter(([id]) => id !== drop).map(([id, at]) => [id, tr.mapping.map(at)]));
      return hold ? next.set(...hold) : next;
    },
  },
});
/** Keep the place for files dropped at a point of the window: what `takePlace` finds it by, or undefined. */
export function holdPlace(view, point) {
  const at = placeAt(view, point, anyFile(view.state.schema));
  if (at === null) return undefined;
  const id = {};
  view.dispatch(view.state.tr.setMeta(held, { hold: [id, at] }));
  return id;
}
/** Give the place back: where it is now, or null. */
export function takePlace(view, id) {
  const at = held.getState(view.state).get(id) ?? null;
  if (at !== null) view.dispatch(view.state.tr.setMeta(held, { drop: id }));
  return at;
}

/** The plugins for this, and `aim`: show the line for files over a point of the window, or none. */
export function dropping() {
  /** @type {any} */ let line = null;
  const plugin = dropCursor({ color: false, class: 'drop-cursor', width: 3 });
  const { view: draw } = plugin.spec;
  // Its own idea of the place goes by characters, not by what is seen.
  plugin.spec.view = (view) => {
    line = draw(view);
    const forWords = line.computeTarget.bind(line);
    line.computeTarget = (e) => {
      const slice = view.dragging?.slice;
      const blocks = slice && blocksIn(slice, view.state.schema);
      return (blocks ? placeAt(view, { left: e.clientX, top: e.clientY }, blocks) : null) ?? forWords(e);
    };
    return line;
  };
  return {
    plugins: [plugin, heldPlaces],
    aim: (view, point) => line.setCursor(point ? placeAt(view, point, anyFile(view.state.schema)) : null),
  };
}
