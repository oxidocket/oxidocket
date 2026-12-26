// SPDX-License-Identifier: MPL-2.0

import { expect, it } from 'vitest';
import { withMore, withNew } from './lists.js';

const [a, b, c] = ['a', 'b', 'c'].map((id) => ({ id }));

it('takes what was just made once, at either end', () => {
  expect(withNew([a, b], c)).toEqual([a, b, c]);
  expect(withNew([a, b], c, { first: true })).toEqual([c, a, b]);
  const list = [a, { id: 'b', newer: true }];
  expect(withNew(list, b)).toBe(list);
});
it('takes from the next page only what is new', () => {
  expect(withMore([a, b], [b, c, c])).toEqual([a, b, c]);
  expect(withMore([{ version: 3 }], [{ version: 3 }, { version: 2 }], (v) => v.version)).toEqual([{ version: 3 }, { version: 2 }]);
});
