// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { diffText, sections, summary } from './diff.js';

const show = (rows) => rows.map((r) => `${{ same: ' ', add: '+', del: '-', change: '~' }[r.type]}${r.parts ? r.parts.map((p) => ({ same: p.text, add: `{+${p.text}}`, del: `{-${p.text}}` })[p.type]).join('') : r.text}`);

describe('diffText', () => {
  it('finds nothing in equal texts', () => {
    expect(show(diffText('a\nb', 'a\nb'))).toEqual([' a', ' b']);
    expect(diffText('', '')).toEqual([]);
  });
  it('shows lines that came and went', () => {
    expect(show(diffText('a\nb\nc', 'a\nc\nd'))).toEqual([' a', '-b', ' c', '+d']);
    expect(show(diffText('', 'new'))).toEqual(['+new']);
    expect(show(diffText('old', ''))).toEqual(['-old']);
  });
  it('shows the words that changed inside a line', () => {
    expect(show(diffText('Install the server first.', 'Install the client first.'))).toEqual(['~Install the {-server}{+client} first.']);
    expect(show(diffText('one two', 'one two three'))).toEqual(['~one two{+ three}']);
  });
  it('does not mix two lines that have nothing in common', () => {
    expect(show(diffText('apples and pears', 'zebra'))).toEqual(['-apples and pears', '+zebra']);
  });
  it('keeps words of any script and accents whole', () => {
    expect(show(diffText('das große Café ist zu', 'das große Cafés ist zu'))).toEqual(['~das große {-Café}{+Cafés} ist zu']);
  });
  it('treats line ends of Windows as line ends', () => {
    expect(show(diffText('a\r\nb', 'a\nb'))).toEqual([' a', ' b']);
  });
  it('gives both texts back, whatever changed', () => {
    const words = ['alpha', 'beta', 'gamma', '', '- item', 'a b c'];
    let seed = 7;
    const rand = (n) => (seed = (seed * 48271) % 2147483647) % n;
    for (let i = 0; i < 200; i++) {
      const text = () => Array.from({ length: 1 + rand(12) }, () => words[rand(words.length)]).join('\n');
      const [a, b] = [text(), text()];
      const side = (skip, whole) =>
        diffText(a, b)
          .filter((r) => r.type !== skip)
          .map((r) => (r.parts ? r.parts.filter((p) => p.type !== skip).map((p) => p.text).join('') : r.text))
          .join('\n') === whole;
      expect(side('add', a) || a === '').toBe(true);
      expect(side('del', b) || b === '').toBe(true);
    }
  });
  it('stays fast when two long texts have nothing in common', () => {
    const long = (p) => Array.from({ length: 20_000 }, (_, i) => `${p} ${i}`).join('\n');
    const start = performance.now();
    const rows = diffText(long('a'), long('b'));
    expect(performance.now() - start).toBeLessThan(1500);
    expect(rows.length).toBeGreaterThan(0);
  });
});

describe('sections', () => {
  const lines = (n) => Array.from({ length: n }, (_, i) => `line ${i}`);
  it('folds long unchanged stretches, keeping some lines around each change', () => {
    const a = lines(40);
    const b = a.with(20, 'something else entirely');
    const out = sections(diffText(a.join('\n'), b.join('\n')), 2);
    expect(out.map((s) => [s.folded, s.rows.length])).toEqual([[true, 18], [false, 6], [true, 17]]);
  });
  it('does not fold what is as short as the fold itself', () => {
    expect(sections(diffText('a\nb\nc', 'a\nb\nd'), 1).map((s) => s.folded)).toEqual([false]);
  });
});

describe('summary', () => {
  it('counts lines in words', () => {
    expect(summary(diffText('a\nb', 'a\nb'))).toBe('No changes to the text');
    expect(summary(diffText('a', 'a\nb\nc'))).toBe('2 lines added');
    expect(summary(diffText('the cat sat\nx', 'the dog sat'))).toBe('1 line changed, 1 line removed');
  });
});
