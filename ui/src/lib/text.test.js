// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import vectors from '../../../crates/oxidocket/tests/fixtures/titles.json';
import { cleanTitle, inWords, stripBidi } from './text.js';

describe('stripBidi', () => {
  it('removes embedding, override and isolate controls', () => {
    expect(stripBidi('pay ‮redlof‬ now')).toBe('pay redlof now');
    expect(stripBidi('⁦a⁧b⁨c⁩‪‫‭')).toBe('abc');
  });
  it('keeps ordinary right-to-left text and non-strings', () => {
    expect(stripBidi('שלום world')).toBe('שלום world');
    expect(stripBidi(null)).toBe(null);
  });
});

describe('inWords', () => {
  it.each([
    [['a'], 'a'],
    [['a', 'b'], 'a and b'],
    [['a', 'b', 'c'], 'a, b and c'],
    [['a', 'b', 'c', 'd'], 'a, b and 2 more'],
    [[], ''],
  ])('%j', (names, said) => expect(inWords(names)).toBe(said));
});

/** The vectors that the server tests, too (crates/oxidocket/src/work/mod.rs). */
describe('cleanTitle', () => {
  it.each(vectors)('$title', ({ title, clean }) => {
    expect(cleanTitle(title)).toBe(clean);
  });
});
