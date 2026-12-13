// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { stripBidi } from './text.js';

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
