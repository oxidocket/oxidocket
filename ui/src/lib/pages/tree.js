// SPDX-License-Identifier: MPL-2.0

// The tree of a project's pages, from the flat list the API sends
// (GET /projects/{key}/pages): which rows show, where a page may go, and what
// a live event changes. Pure functions; the screens draw and announce.
//
// A *place* is `{ parent, index }`: the page above (null: the top level) and
// the position among the pages there, not counting the page that moves.

import { MAX_DEPTH } from './paths.js';

/**
 * @typedef {{ id: string, short_id: string, parent_id: string|null, title: string, slug: string, rank: string, updated_at: string }} PageNode
 * @typedef {{ byId: Map<string, PageNode>, below: Map<string|null, PageNode[]> }} Tree
 * @typedef {{ parent: string|null, index: number }} Place
 * @typedef {{ node: PageNode, depth: number, position: number, size: number, parent: boolean, expanded: boolean }} Row
 */

// Ranks compare as plain strings, on the server too.
const compare = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const NONE = [];

/** @param {PageNode[]} nodes @returns {Tree} */
export function buildTree(nodes) {
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const below = new Map();
  for (const n of nodes) {
    const parent = byId.has(n.parent_id) ? n.parent_id : null;
    if (!below.has(parent)) below.set(parent, []);
    below.get(parent).push(n);
  }
  for (const list of below.values()) list.sort((a, b) => compare(a.rank, b.rank) || compare(a.id, b.id));
  return { byId, below };
}

/** The pages directly below one (null: the top level), in order. */
export const childrenOf = (tree, id) => tree.below.get(id) ?? NONE;
const parentOf = (tree, id) => {
  const parent = tree.byId.get(id)?.parent_id;
  return tree.byId.has(parent) ? parent : null;
};

/** The pages above one, from the top level down. */
export function lineOf(tree, id) {
  const line = [];
  for (let up = parentOf(tree, id); up !== null && line.length <= MAX_DEPTH; up = parentOf(tree, up)) line.unshift(tree.byId.get(up));
  return line;
}

/** A page and every page below it. @returns {Set<string>} */
export function subtreeOf(tree, id) {
  const ids = new Set([id]);
  for (const at of ids) for (const n of childrenOf(tree, at)) ids.add(n.id);
  return ids;
}

const heightOf = (tree, id) => 1 + Math.max(0, ...childrenOf(tree, id).map((n) => heightOf(tree, n.id)));

/** Would `id`, with what is below it, be too deep below `parent`? */
export const tooDeep = (tree, id, parent) => parent !== null && lineOf(tree, parent).length + 1 + heightOf(tree, id) > MAX_DEPTH;

/** The rows that show. @param {Set<string>} expanded @returns {Row[]} */
export function treeRows(tree, expanded) {
  const rows = [];
  const add = (parent, depth) => {
    const list = childrenOf(tree, parent);
    list.forEach((node, i) => {
      const isParent = tree.below.has(node.id);
      const open = isParent && expanded.has(node.id);
      rows.push({ node, depth, position: i + 1, size: list.length, parent: isParent, expanded: open });
      if (open) add(node.id, depth + 1);
    });
  };
  add(null, 1);
  return rows;
}

/** `expanded`, with every page above `id` open. */
export const expandTo = (tree, expanded, id) => new Set([...expanded, ...lineOf(tree, id).map((n) => n.id)]);

// ---- Places ----------------------------------------------------------------

/** The pages below `parent` without the moving one. */
const others = (tree, parent, id) => childrenOf(tree, parent).filter((n) => n.id !== id);

/** @returns {Place} */
export function placeOf(tree, id) {
  const parent = parentOf(tree, id);
  return { parent, index: childrenOf(tree, parent).findIndex((n) => n.id === id) };
}
export const samePlace = (a, b) => a.parent === b.parent && a.index === b.index;

/** The place right after a page that is not the moving one. */
function after(tree, sibling, id) {
  const parent = parentOf(tree, sibling);
  return { parent, index: others(tree, parent, id).findIndex((n) => n.id === sibling) + 1 };
}

/**
 * One step of a keyboard move. Up and down go past a sibling, and out of the
 * branch at its ends; right goes into the page above; left goes out, behind
 * the parent.
 * @param {Tree} tree @param {string} id the moving page @param {Place} at
 * @param {'up'|'down'|'left'|'right'|'home'|'end'} dir @returns {Place}
 */
export function step(tree, id, at, dir) {
  const list = others(tree, at.parent, id);
  const behindParent = () => (at.parent === null ? at : after(tree, at.parent, id));
  switch (dir) {
    case 'up': {
      if (at.index > 0) return { ...at, index: at.index - 1 };
      const out = behindParent();
      return out === at ? at : { ...out, index: out.index - 1 };
    }
    case 'down':
      return at.index < list.length ? { ...at, index: at.index + 1 } : behindParent();
    case 'left':
      return behindParent();
    case 'right': {
      const above = list[at.index - 1];
      return !above || tooDeep(tree, id, above.id) ? at : { parent: above.id, index: others(tree, above.id, id).length };
    }
    case 'home':
      return { ...at, index: 0 };
    default:
      return { ...at, index: list.length };
  }
}

/** "Inside Guides, position 2 of 5" */
export function describePlace(tree, id, { parent, index }) {
  const where = parent === null ? 'Top level' : `Inside ${tree.byId.get(parent)?.title}`;
  return `${where}, position ${index + 1} of ${others(tree, parent, id).length + 1}`;
}

/** The body of `POST /pages/{page}/move` for a place. */
export function asMove(tree, id, { parent, index }) {
  const list = others(tree, parent, id);
  if (!list.length) return { parent_id: parent };
  return index > 0 ? { parent_id: parent, after_id: list[Math.min(index, list.length) - 1].id } : { parent_id: parent, before_id: list[0].id };
}

/** The nodes with one moved, until the server says its rank. */
export function applyMove(nodes, tree, id, { parent, index }) {
  const before = others(tree, parent, id)[index - 1];
  // Ranks have a fixed width: a longer one stands right behind its beginning, and '' before all.
  return nodes.map((n) => (n.id === id ? { ...n, parent_id: parent, rank: before ? `${before.rank}~` : '' } : n));
}

// How far levels stand apart, in px: the first ones clearly, deep ones only a
// little, so a title never runs out of room. The sidebar has less of it.
const FULL_STEPS = 6;
const WIDE = [16, 5];
const NARROW = [12, 3];
/** How far a row of this level stands from the edge, in px. */
export function indentOf(depth, narrow = false) {
  const [step, small] = narrow ? NARROW : WIDE;
  return step * Math.min(depth - 1, FULL_STEPS) + small * Math.max(0, depth - 1 - FULL_STEPS);
}
/** The level a point this far from the edge is on. */
export function depthAt(x, narrow = false) {
  let depth = 1;
  while (depth < MAX_DEPTH && indentOf(depth + 1, narrow) <= x) depth++;
  return depth;
}

// The parts of a row where a drop goes before and after it; between them it goes inside.
const EDGE = 0.28;

/**
 * Where a page dropped at a pointer goes. Between two rows several levels are
 * possible (the end of a branch); the pointer's own level chooses.
 * @param {Tree} tree @param {Row[]} rows the rows showing @param {string} id
 * @param {{ row: number, part: number, depth: number }} at the row under the pointer, how far down it (0 to 1) and the level
 * @returns {null | { place: Place, inside?: string, line?: { row: number, depth: number } }}
 */
export function dropAt(tree, rows, id, { row, part, depth }) {
  const moving = subtreeOf(tree, id);
  const over = rows[row];
  if (!over) return null;
  if (part > EDGE && part < 1 - EDGE) {
    if (moving.has(over.node.id) || tooDeep(tree, id, over.node.id)) return null;
    return { place: { parent: over.node.id, index: others(tree, over.node.id, id).length }, inside: over.node.id };
  }
  const gap = part <= EDGE ? row : row + 1;
  const above = rows[gap - 1];
  if (!above) return { place: { parent: null, index: 0 }, line: { row: 0, depth: 1 } };
  const least = rows[gap]?.depth ?? 1;
  let level = Math.max(least, Math.min(depth, above.depth));
  const line = [...lineOf(tree, above.node.id).map((n) => n.id), above.node.id];
  // Next to itself, or to what moves along: it stays where it is.
  const own = line.indexOf(id);
  if (own >= 0 && level > own) return { place: placeOf(tree, id), line: { row: gap, depth: own + 1 } };
  let place;
  if (level > above.depth) place = { parent: above.node.id, index: 0 };
  else place = after(tree, line[level - 1], id);
  return tooDeep(tree, id, place.parent) ? null : { place, line: { row: gap, depth: level } };
}

// ---- Finding ---------------------------------------------------------------

/** Pages with every word of `query` in their title, with the pages above each. */
export function findPages(tree, query, { limit = Infinity } = {}) {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const found = [];
  if (!words.length) return found;
  for (const node of tree.byId.values()) {
    const title = node.title.toLowerCase();
    if (words.every((w) => title.includes(w)) && found.push({ node, line: lineOf(tree, node.id) }) >= limit) break;
  }
  return found;
}

// ---- Live events -------------------------------------------------------------

/**
 * What an event changes. Events carry no titles, so some pages must be fetched
 * (`fetch`: their ids), or the whole tree ('all').
 * @param {PageNode[]} nodes @param {{ kind: string, data?: any, receivedAt?: number }} ev
 * @returns {{ nodes: PageNode[], fetch: string[] | 'all' }}
 */
export function applyEvent(nodes, { kind, data, receivedAt }) {
  const id = data?.page_id;
  const known = nodes.some((n) => n.id === id);
  const patch = (changes) => nodes.map((n) => (n.id === id ? { ...n, ...changes } : n));
  const without = () => {
    const gone = subtreeOf(buildTree(nodes), id);
    return nodes.filter((n) => !gone.has(n.id));
  };
  switch (kind) {
    case 'resync':
    case 'page.restored': // says neither its rank nor what came back with it
      return { nodes, fetch: 'all' };
    case 'page.created':
      return { nodes, fetch: known ? [] : [id] };
    case 'page.updated':
      if (data.fields?.some((f) => f !== 'body')) return { nodes, fetch: [id] };
      return { nodes: patch({ updated_at: new Date(receivedAt).toISOString() }), fetch: [] };
    case 'page.moved':
      if (!('rank' in data)) return { nodes: without(), fetch: [] }; // to another project
      if (!known) return { nodes, fetch: 'all' };
      return { nodes: patch({ parent_id: data.parent_id, rank: data.rank }), fetch: data.fields.includes('parent_id') ? [id] : [] };
    case 'page.reranked': {
      const ranks = new Map(data.ranks.map((r) => [r.id, r.rank]));
      return { nodes: nodes.map((n) => (ranks.has(n.id) ? { ...n, rank: ranks.get(n.id) } : n)), fetch: [] };
    }
    case 'page.deleted':
      return { nodes: without(), fetch: [] };
    default:
      return { nodes, fetch: [] };
  }
}
