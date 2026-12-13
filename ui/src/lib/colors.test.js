// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { colorLabel, colorName } from './colors.js';

describe('colorName', () => {
  it('names the preset swatches', () => {
    expect(colorName('#3fb889')).toBe('Green');
    expect(colorName('#4f8fd8')).toBe('Blue');
    expect(colorName('#64748b')).toBe('Slate');
    expect(colorName('#C86FAE')).toBe('Pink');
  });
  it('names any other colour by its hue, lightness and saturation', () => {
    expect(colorName('#ff0000')).toBe('Red');
    expect(colorName('#00ff00')).toBe('Green');
    expect(colorName('#808080')).toBe('Grey');
    expect(colorName('#000000')).toBe('Black');
    expect(colorName('#ffffff')).toBe('White');
    expect(colorName('not a colour')).toBe('Colour');
  });
  it('labels a swatch with its name and value', () => {
    expect(colorLabel('#3fb889')).toBe('Green #3fb889');
  });
});
