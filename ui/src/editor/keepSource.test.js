// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { expectLinear } from '../lib/testing.js';
import { alignLines } from './alignLines.js';
import { keepEnds, keepLines } from './keepSource.js';

describe('alignLines', () => {
  it('finds the lines that are still there', () => {
    expect([...alignLines(['a', 'b', 'c', 'd'], ['a', 'x', 'c', 'c', 'd'])]).toEqual([0, -1, -1, 2, 3]);
  });
  it('still does in a text too large to compare every pair', async () => {
    const old = Array.from({ length: 6000 }, (_, i) => `line ${i}`);
    const now = old.map((line, i) => (i % 10 === 0 || i === 5999 ? `${line}!` : line));
    const from = [...alignLines(old, now)];
    expect(from.filter((at, i) => at !== (old[i] === now[i] ? i : -1))).toEqual([]);
    await expectLinear((n) => Array.from({ length: n }, (_, i) => `${i % 5}`), (lines) => alignLines(['x', ...lines, 'x'], ['y', ...lines.toReversed(), 'y']), 5000);
  });
});

describe('keepLines', () => {
  it('gives a line that says the same its old spelling', () => {
    const spelled = ['| a | b |', '| - | - |', '| 1 | 2 |'];
    expect(keepLines('|a|b|\n|-|-|\n|1|2|', '| a | b |\n| - | - |\n| 1 | 3 |', (from, to) => spelled.slice(from, to))).toBe('|a|b|\n|-|-|\n| 1 | 3 |');
  });
});

describe('keepEnds', () => {
  it.each([
    ['all Windows', 'a\r\nb\r\n', 'a\nnew\nb\n', 'a\r\nnew\r\nb\r\n'],
    ['mixed', 'a\r\nb\nc\rd', 'a\nB\nc\nd', 'a\r\nB\nc\rd'],
    ['a line added at the end', 'a\r\nb', 'a\nb\nc', 'a\r\nb\r\nc'],
    ['none', 'a\nb', 'a\nx', 'a\nx'],
  ])('%s', (_, source, text, out) => expect(keepEnds(source, text)).toBe(out));
});
