// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { typedText } from './typeahead.js';

const key = (k, mods = {}) => ({ key: k, ctrlKey: false, metaKey: false, altKey: false, isComposing: false, ...mods });

describe('typed text, kept while an editor opens', () => {
  it('keeps characters and Enter', () => {
    expect(typedText(key('a'))).toBe('a');
    expect(typedText(key('Ä'))).toBe('Ä');
    expect(typedText(key(' '))).toBe(' ');
    expect(typedText(key('Enter'))).toBe('\n');
  });
  it('leaves shortcuts, navigation and composition alone', () => {
    expect(typedText(key('k', { metaKey: true }))).toBe(null);
    expect(typedText(key('s', { ctrlKey: true }))).toBe(null);
    expect(typedText(key('Escape'))).toBe(null);
    expect(typedText(key('ArrowDown'))).toBe(null);
    expect(typedText(key('Tab'))).toBe(null);
    expect(typedText(key('a', { isComposing: true }))).toBe(null);
  });
});
