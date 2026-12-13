// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { wrappedCount } from './chips.js';

describe('label chips', () => {
  it('counts the chips that wrapped out of the first row', () => {
    expect(wrappedCount([0, 0, 0])).toBe(0);
    expect(wrappedCount([0, 0, 22, 22])).toBe(2);
    expect(wrappedCount([2, 24])).toBe(1);
    expect(wrappedCount([])).toBe(0);
  });
});
