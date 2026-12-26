// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { highlight } from './fuzzy.js';
import { matchIndices, snippetParts } from './matches.js';

const marked = (text, query, opts) => highlight(text, matchIndices(text, query, opts)).filter((p) => p.match).map((p) => p.text);

describe('what a search found', () => {
  it('is marked word by word, in any case', () => {
    expect(marked('Restore the Backups', 'backup restore')).toEqual(['Restore', 'Backup']);
    expect(marked('Übergabe', 'über')).toEqual(['Über']);
    expect(marked('nothing', 'backup')).toEqual([]);
    expect(marked('nothing', ' .,- ')).toEqual([]);
  });
  it('is marked in a text only where a word begins with it, as the server looks', () => {
    expect(marked('a restart, a start', 'start', { starts: true })).toEqual(['start']);
    expect(marked('restart', 'start')).toEqual(['start']);
  });
  it('takes what was typed as words, never as a pattern', () => {
    expect(marked('a+b (c) [d]', 'c) [d')).toEqual(['c', 'd']);
    expect(marked('aaaa', '(a+)+$')).toEqual(['aaaa']);
  });
  it('keeps the places right after characters that change length in lower case', () => {
    expect(marked('İİ backup', 'backup')).toEqual(['backup']);
  });
});

describe('snippets', () => {
  const text = (parts) => parts.map((p) => p.text).join('');
  it('are the words that the server found, as they are, with the match marked', () => {
    const found = 'the backup: def __init__(self): return rows[i](x) # *not bold*, `a` > 1. b';
    const parts = snippetParts(found, 'backup');
    expect(text(parts)).toBe(found);
    expect(parts.filter((p) => p.match).map((p) => p.text)).toEqual(['backup']);
  });
  it('begin shortly before the match, so that a narrow screen shows it', () => {
    const parts = snippetParts(`${'before '.repeat(12)}the backup ${'after '.repeat(20)}`, 'backup');
    expect(text(parts).startsWith('…')).toBe(true);
    expect(text(parts).indexOf('backup')).toBeLessThan(32);
  });
  it('do not cut a text without spaces at nothing', () => {
    const parts = snippetParts(`${'长'.repeat(80)}backup`, 'backup');
    expect(text(parts).length).toBeGreaterThan(80);
  });
  it('are nothing without a text, and take out what turns words around', () => {
    expect(snippetParts(null, 'x')).toEqual([]);
    expect(text(snippetParts('a\u202Eb', 'x'))).toBe('ab');
  });
});
