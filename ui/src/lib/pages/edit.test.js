// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it, vi } from 'vitest';
import { baseFrom, changedFields, clashes, rebase, savePage } from './edit.js';

const base = { version: 3, title: 'Guide', body: 'one' };
const conflict = (current) => Object.assign(new Error('stale'), { status: 409, problem: { current } });

describe('an edit', () => {
  it('starts from the text of a page, whatever else it has', () => {
    expect(baseFrom({ id: 'x', slug: 'guide', ...base })).toEqual(base);
  });
  it('is what differs from where it started', () => {
    expect(changedFields(base, { title: 'Guide', body: 'one' })).toEqual({});
    expect(changedFields(base, { title: ' Guide ', body: 'two' })).toEqual({ body: 'two' });
    expect(changedFields(base, { title: 'New', body: 'one' })).toEqual({ title: 'New' });
  });
  it('clashes only where both sides changed, to different things', () => {
    const draft = { title: 'Mine', body: 'one' };
    expect(clashes(base, draft, { version: 4, title: 'Guide', body: 'theirs' })).toEqual([]);
    expect(clashes(base, draft, { version: 4, title: 'Theirs', body: 'one' })).toEqual(['title']);
    expect(clashes(base, draft, { version: 4, title: 'Mine', body: 'one' })).toEqual([]);
  });
});

describe('going on from their version', () => {
  const theirs = { version: 9, title: 'Theirs', body: 'theirs', slug: 'x' };
  it('keeps what you changed and never undoes what you did not touch', () => {
    const next = rebase(base, { title: 'Guide', body: 'mine' }, theirs);
    expect(next).toEqual({ base: { version: 9, title: 'Theirs', body: 'theirs' }, draft: { title: 'Theirs', body: 'mine' } });
    expect(changedFields(next.base, next.draft)).toEqual({ body: 'mine' });
  });
  it('gives up only the fields you let go', () => {
    expect(rebase(base, { title: 'Mine', body: 'mine' }, theirs, ['body']).draft).toEqual({ title: 'Mine', body: 'theirs' });
  });
});

describe('saving', () => {
  it('sends only what changed', async () => {
    const patch = vi.fn(async () => 'saved');
    expect(await savePage(patch, base, { title: 'Guide', body: 'two' })).toEqual({ page: 'saved' });
    expect(patch).toHaveBeenCalledWith({ version: 3, body: 'two' });
  });
  it('sends nothing when nothing changed', async () => {
    const patch = vi.fn();
    expect(await savePage(patch, base, { title: 'Guide', body: 'one' })).toEqual({ page: null });
    expect(patch).not.toHaveBeenCalled();
  });
  it('goes on by itself when someone changed the other field', async () => {
    const patch = vi.fn().mockRejectedValueOnce(conflict({ version: 7, title: 'Theirs', body: 'one' })).mockResolvedValueOnce('saved');
    expect(await savePage(patch, base, { title: 'Guide', body: 'two' })).toEqual({ page: 'saved' });
    expect(patch).toHaveBeenLastCalledWith({ version: 7, body: 'two' });
  });
  it('stops with their page when both changed the same field', async () => {
    const theirs = { version: 7, title: 'Guide', body: 'theirs' };
    const patch = vi.fn().mockRejectedValue(conflict(theirs));
    expect(await savePage(patch, base, { title: 'Guide', body: 'two' })).toEqual({ clash: theirs });
    expect(patch).toHaveBeenCalledTimes(1);
  });
  it('does not try forever, and passes other failures on', async () => {
    const patch = vi.fn().mockRejectedValue(conflict({ version: 7, title: 'x', body: 'one' }));
    await expect(savePage(patch, base, { title: 'Guide', body: 'two' })).rejects.toThrow('stale');
    expect(patch.mock.calls.length).toBeLessThan(6);
    // A page in the trash is a conflict too, without a current page.
    await expect(savePage(vi.fn().mockRejectedValue(conflict(undefined)), base, { title: 'Guide', body: 'two' })).rejects.toThrow('stale');
  });
});
