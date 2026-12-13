// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { withoutImages } from './banner.js';

describe('withoutImages', () => {
  it('drops images from rendered banner HTML and keeps the rest', () => {
    expect(withoutImages('<p>Hi <img src="https://x/y.png" alt="a > b"> there <strong>now</strong></p>')).toBe('<p>Hi  there <strong>now</strong></p>');
    expect(withoutImages('<p><IMG SRC="/a.png"></p>')).toBe('<p></p>');
  });
});
