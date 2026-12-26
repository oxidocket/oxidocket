// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import vectors from '../../../../crates/oxidocket/tests/fixtures/page_paths.json';
import { baseOf, basePath, buildPath, freeSlug, isShortId, pagesHref, parsePath, permanentPath, samePath, slugify, splitId } from './paths.js';

const baseFrom = (v) => (v.project ? { project: v.project } : { space: v.space });

describe('page addresses (shared with the server)', () => {
  it.each(vectors.slugs.filter((v) => !v.server))('names $title "$slug"', ({ title, slug }) => {
    expect(slugify(title)).toBe(slug);
  });
  it.each(vectors.free)('finds a free name for $slug', ({ slug, taken, free }) => {
    expect(freeSlug(slug, new Set(taken))).toBe(free);
  });
  it.each(vectors.paths)('builds $path', (v) => {
    expect(buildPath(baseFrom(v), v.slugs, v.short_id)).toBe(v.path);
  });
  it.each(vectors.read)('reads "$path"', (v) => {
    const read = parsePath(v.path);
    if (v.none) expect(read).toBeNull();
    else if (v.permanent) expect(read).toEqual({ permanent: v.permanent });
    else expect(read).toEqual({ base: baseFrom(v), slugs: v.slugs });
  });
  it.each(vectors.last_segments)('splits $segment', (v) => {
    expect(splitId(v.segment)).toEqual(v.short_id ? { slug: v.slug, shortId: v.short_id } : null);
  });
});

describe('screens', () => {
  it('have addresses of their own beside the pages', () => {
    expect(pagesHref({ project: 'OXI' })).toBe('/projects/OXI/pages');
    expect(pagesHref({ project: 'OXI' }, { view: 'trash' })).toBe('/projects/OXI/pages?view=trash');
    expect(pagesHref({ space: 'ada' }, { view: 'new', parent: undefined })).toBe('/u/ada?view=new');
    expect(basePath({ space: 'zoë b' })).toBe('/u/zo%C3%AB%20b');
    expect(permanentPath('k7m2qx9a')).toBe('/p/k7m2qx9a');
  });
  it('come from the page: its project, or its space', () => {
    expect(baseOf({ project: { key: 'OXI' }, space: null })).toEqual({ project: 'OXI' });
    expect(baseOf({ project: { key: null }, space: { name: 'ada' } })).toEqual({ space: 'ada' });
  });
  it('compare encoded and plain addresses as the same', () => {
    expect(samePath('/projects/OXI/pages/café-k7m2qx9a', '/projects/OXI/pages/caf%C3%A9-k7m2qx9a')).toBe(true);
    expect(samePath('/projects/OXI/pages/a-k7m2qx9a/', '/projects/OXI/pages/a-k7m2qx9a')).toBe(false);
    expect(samePath('/%ff', '/a')).toBe(false);
  });
  it('know a short id from a word', () => {
    expect(isShortId('k7m2qx9a')).toBe(true);
    for (const s of ['abcdefgh', 'K7M2QX9A', 'k7m2qx9', 'k7m2qx9l', undefined]) expect(isShortId(s)).toBe(false);
  });
});
