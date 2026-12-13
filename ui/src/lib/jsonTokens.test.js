// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { tokenize } from './jsonTokens.js';

const types = (s) => tokenize(s).filter((t) => t.type !== 'plain').map((t) => [t.type, t.text]);

describe('tokenize', () => {
  it('classifies keys, strings, numbers, literals', () => {
    expect(types('{"a": "x", "n": -1.5e3, "t": true, "z": null}')).toEqual([
      ['key', '"a"'],
      ['string', '"x"'],
      ['key', '"n"'],
      ['number', '-1.5e3'],
      ['key', '"t"'],
      ['literal', 'true'],
      ['key', '"z"'],
      ['literal', 'null'],
    ]);
  });

  it('handles escaped quotes inside strings', () => {
    expect(types('{"k": "say \\"hi\\""}')[1]).toEqual(['string', '"say \\"hi\\""']);
  });

  it('round-trips the input text exactly', () => {
    const s = JSON.stringify({ a: [1, { b: 'c<script>' }], d: false }, null, 2);
    expect(tokenize(s).map((t) => t.text).join('')).toBe(s);
  });
});
