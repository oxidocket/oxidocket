// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { applyEvent, applyMove, asMove, buildTree, depthAt, describePlace, dropAt, expandTo, findPages, indentOf, lineOf, placeOf, step, subtreeOf, tooDeep, treeRows } from './tree.js';

const node = (id, parent_id, rank, title = id.toUpperCase()) => ({ id, short_id: `s${id}`, parent_id, rank, title, slug: id, updated_at: '2026-01-01T00:00:00Z' });
// a            b     c
// ├ a1         └ b1
// │ └ a11
// └ a2
const NODES = [node('c', null, '30'), node('a', null, '10'), node('b', null, '20'), node('a2', 'a', '20'), node('a1', 'a', '10'), node('a11', 'a1', '10'), node('b1', 'b', '10')];
const tree = buildTree(NODES);
const all = new Set(['a', 'a1', 'b']);
const shape = (t, expanded = all) => treeRows(t, expanded).map((r) => `${'.'.repeat(r.depth - 1)}${r.node.id}`).join(' ');

describe('treeRows', () => {
  it('lists the open branches in order, with what a screen reader needs', () => {
    expect(shape(tree)).toBe('a .a1 ..a11 .a2 b .b1 c');
    expect(shape(tree, new Set(['a']))).toBe('a .a1 .a2 b c');
    expect(treeRows(tree, new Set(["a"]))[2]).toMatchObject({ depth: 2, position: 2, size: 2, parent: false, expanded: false });
    expect(treeRows(tree, new Set(['a']))[0]).toMatchObject({ parent: true, expanded: true, size: 3, position: 1 });
  });
  it('orders by rank as plain strings, not as a language would', () => {
    expect(shape(buildTree([node('x', null, 'a'), node('y', null, 'B')]))).toBe('y x');
  });
  it('shows a page whose parent is not known (yet) at the top, not nowhere', () => {
    expect(shape(buildTree([node('x', 'gone', '10')]))).toBe('x');
  });
  it('copes with thousands of pages and the deepest tree', () => {
    const many = Array.from({ length: 10_000 }, (_, i) => node(`n${i}`, i % 20 ? `n${i - 1}` : null, String(i).padStart(6, '0')));
    const big = buildTree(many);
    const rows = treeRows(big, new Set(many.map((n) => n.id)));
    expect(rows).toHaveLength(10_000);
    expect(rows[19].depth).toBe(20);
  });
});

describe('lines and subtrees', () => {
  it('finds the pages above and below one', () => {
    expect(lineOf(tree, 'a11').map((n) => n.id)).toEqual(['a', 'a1']);
    expect([...subtreeOf(tree, 'a')].sort()).toEqual(['a', 'a1', 'a11', 'a2']);
    expect([...expandTo(tree, new Set(['b']), 'a11')].sort()).toEqual(['a', 'a1', 'b']);
  });
  it('knows when a branch would get too deep', () => {
    const line = Array.from({ length: 19 }, (_, i) => node(`n${i}`, i ? `n${i - 1}` : null, '10'));
    const deep = buildTree([...line, ...NODES]);
    expect(tooDeep(deep, 'c', 'n18')).toBe(false);
    expect(tooDeep(deep, 'b', 'n18')).toBe(true);
    expect(tooDeep(deep, 'b', null)).toBe(false);
  });
});

describe('moving by keyboard', () => {
  const walk = (id, ...dirs) => dirs.reduce((at, dir) => step(tree, id, at, dir), placeOf(tree, id));
  it('goes past siblings, and out of a branch at its ends', () => {
    expect(walk('a2', 'up')).toEqual({ parent: 'a', index: 0 });
    expect(walk('a2', 'up', 'up')).toEqual({ parent: null, index: 0 });
    expect(walk('a2', 'down')).toEqual({ parent: null, index: 1 });
    expect(walk('a', 'up')).toEqual({ parent: null, index: 0 });
    expect(walk('c', 'down')).toEqual({ parent: null, index: 2 });
  });
  it('goes into the page above, and out behind the parent', () => {
    expect(walk('c', 'right')).toEqual({ parent: 'b', index: 1 });
    expect(walk('a', 'right')).toEqual({ parent: null, index: 0 });
    expect(walk('a11', 'left')).toEqual({ parent: 'a', index: 1 });
    expect(walk('a11', 'left', 'left', 'left')).toEqual({ parent: null, index: 1 });
  });
  it('goes to the ends', () => {
    expect(walk('b', 'home')).toEqual({ parent: null, index: 0 });
    expect(walk('b', 'end')).toEqual({ parent: null, index: 2 });
  });
  it('does not go deeper than pages can be', () => {
    const line = Array.from({ length: 20 }, (_, i) => node(`n${i}`, i ? `n${i - 1}` : null, '10'));
    const deep = buildTree([...line, node('x', 'n18', '20')]);
    expect(step(deep, 'x', placeOf(deep, 'x'), 'right')).toEqual({ parent: 'n18', index: 1 });
  });
  it('says where the page would be', () => {
    expect(describePlace(tree, 'c', { parent: 'a', index: 1 })).toBe('Inside A, position 2 of 3');
    expect(describePlace(tree, 'c', { parent: null, index: 2 })).toBe('Top level, position 3 of 3');
  });
});

describe('a move', () => {
  const moved = (id, place) => shape(buildTree(applyMove(NODES, tree, id, place)), new Set(['a', 'a1', 'b', 'b1', 'c']));
  it('shows at once where the server will put it', () => {
    expect(moved('c', { parent: null, index: 0 })).toBe('c a .a1 ..a11 .a2 b .b1');
    expect(moved('a', { parent: 'b', index: 1 })).toBe('b .b1 .a ..a1 ...a11 ..a2 c');
    expect(moved('a11', { parent: 'c', index: 0 })).toBe('a .a1 .a2 b .b1 c .a11');
    expect(moved('a', { parent: null, index: 1 })).toBe('b .b1 a .a1 ..a11 .a2 c');
  });
  it('is asked for by a neighbor', () => {
    expect(asMove(tree, 'c', { parent: 'a', index: 0 })).toEqual({ parent_id: 'a', before_id: 'a1' });
    expect(asMove(tree, 'c', { parent: 'a', index: 2 })).toEqual({ parent_id: 'a', after_id: 'a2' });
    expect(asMove(tree, 'c', { parent: 'a11', index: 0 })).toEqual({ parent_id: 'a11' });
    expect(asMove(tree, 'a', { parent: null, index: 1 })).toEqual({ parent_id: null, after_id: 'b' });
  });
});

describe('dropping with a pointer', () => {
  const rows = treeRows(tree, all); // a .a1 ..a11 .a2 b .b1 c
  const at = (id, row, part, depth) => dropAt(tree, rows, id, { row, part, depth })?.place ?? null;
  it('puts a page inside the one under the pointer', () => {
    expect(at('c', 0, 0.5, 1)).toEqual({ parent: 'a', index: 2 });
    expect(at('a2', 0, 0.5, 1)).toEqual({ parent: 'a', index: 1 });
  });
  it('puts it between two, at the level the pointer is on', () => {
    expect(at('c', 1, 0.1, 1)).toEqual({ parent: 'a', index: 0 });
    expect(at('c', 3, 0.9, 2)).toEqual({ parent: 'a', index: 2 });
    expect(at('c', 3, 0.9, 1)).toEqual({ parent: null, index: 1 });
    expect(at('c', 0, 0.1, 1)).toEqual({ parent: null, index: 0 });
    expect(at('a', 6, 0.9, 5)).toEqual({ parent: null, index: 2 });
  });
  it('never inside itself or what is below it', () => {
    expect(at('a', 2, 0.5, 3)).toBeNull();
    expect(at('a', 0, 0.5, 1)).toBeNull();
    expect(at('a', 2, 0.9, 3)).toEqual(placeOf(tree, 'a'));
  });
  it('shows the line where it will land', () => {
    expect(dropAt(tree, rows, 'c', { row: 3, part: 0.9, depth: 1 })).toMatchObject({ line: { row: 4, depth: 1 } });
    expect(dropAt(tree, rows, 'c', { row: 0, part: 0.5, depth: 1 })).toMatchObject({ inside: 'a' });
  });
});

describe('indentation', () => {
  it('gets smaller in deep trees, and leads back to the level', () => {
    expect([1, 2, 7, 8, 20].map((d) => indentOf(d))).toEqual([0, 16, 96, 101, 161]);
    expect(indentOf(20, true)).toBeLessThan(115);
    for (const narrow of [true, false]) for (let d = 1; d <= 20; d++) expect(depthAt(indentOf(d, narrow) + 2, narrow)).toBe(d);
    expect(depthAt(-40)).toBe(1);
    expect(depthAt(5000)).toBe(20);
  });
});

describe('finding pages', () => {
  it('matches every word, anywhere in the title, and says where the page is', () => {
    const named = buildTree([node('g', null, '1', 'Guides'), node('i', 'g', '1', 'Install on Kubernetes'), node('j', 'g', '2', 'Install with Podman')]);
    expect(findPages(named, 'kube INST').map((f) => [f.node.id, f.line.map((n) => n.title)])).toEqual([['i', ['Guides']]]);
    expect(findPages(named, '  ')).toEqual([]);
    expect(findPages(named, 'install', { limit: 1 })).toHaveLength(1);
  });
});

describe('live events', () => {
  const ev = (kind, data) => ({ kind, data, receivedAt: Date.parse('2026-02-02T00:00:00Z') });
  const after = (kind, data) => applyEvent(NODES, ev(kind, data));
  it('moves and ranks pages in place', () => {
    const { nodes, fetch } = after('page.moved', { page_id: 'c', parent_id: 'a', rank: '15', fields: ['rank', 'parent_id'] });
    expect(shape(buildTree(nodes))).toBe('a .a1 ..a11 .c .a2 b .b1');
    expect(fetch).toEqual(['c']); // its slug may have changed among its new siblings
    expect(after('page.moved', { page_id: 'c', parent_id: null, rank: '05', fields: ['rank'] }).fetch).toEqual([]);
    expect(shape(buildTree(after('page.reranked', { ranks: [{ id: 'a', rank: '90' }] }).nodes), new Set())).toBe('b c a');
  });
  it('takes away what was deleted or left the project, with all below', () => {
    expect(shape(buildTree(after('page.deleted', { page_id: 'a' }).nodes))).toBe('b .b1 c');
    expect(shape(buildTree(after('page.moved', { page_id: 'a', fields: ['project'] }).nodes))).toBe('b .b1 c');
  });
  it('asks for what an event cannot say: titles', () => {
    expect(after('page.created', { page_id: 'new', parent_id: null, rank: '40' }).fetch).toEqual(['new']);
    expect(after('page.updated', { page_id: 'a', fields: ['title', 'slug'] }).fetch).toEqual(['a']);
  });
  it('asks for the whole tree when it cannot tell what arrived, or where', () => {
    expect(after('page.restored', { page_id: 'z', pages: 1 }).fetch).toBe('all');
    expect(after('page.restored', { page_id: 'z', pages: 3 }).fetch).toBe('all');
    expect(after('page.moved', { page_id: 'z', parent_id: null, rank: '1', fields: ['rank', 'project'] }).fetch).toBe('all');
    expect(after('resync').fetch).toBe('all');
  });
  it('only notes the time of a change to the text', () => {
    const { nodes, fetch } = after('page.updated', { page_id: 'a', fields: ['body'] });
    expect(fetch).toEqual([]);
    expect(nodes.find((n) => n.id === 'a').updated_at).toBe('2026-02-02T00:00:00.000Z');
  });
  it('ignores events about other things', () => {
    expect(after('issue.updated', { page_id: 'a' })).toEqual({ nodes: NODES, fetch: [] });
  });
});
