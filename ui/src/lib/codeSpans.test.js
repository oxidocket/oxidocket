// SPDX-License-Identifier: MPL-2.0

import { expect, it } from 'vitest';
import { codeSpans } from './codeSpans.js';

it.each([
  ['a `b` c', ['a ', '`b`', ' c']],
  ['``a ` b`` c', ['``a ` b``', ' c']],
  ['a ` b `` c', ['a ` b `` c']],
  ['`a``b`', ['`a``b`']],
  ['', ['']],
])('splits %s', (line, pieces) => {
  const out = codeSpans(line);
  expect(out.map((p) => p.text)).toEqual(pieces);
  expect(out.filter((p) => p.code).map((p) => p.text)).toEqual(pieces.filter((p) => /^(`+)[^]*[^`]\1$/.test(p)));
});
