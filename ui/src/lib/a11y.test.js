// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it, vi } from 'vitest';
import { focusPageHeading } from './a11y.js';

function el(attrs = {}) {
  const a = { ...attrs };
  return {
    focus: vi.fn(),
    hasAttribute: (n) => n in a,
    setAttribute: (n, v) => (a[n] = v),
    attrs: a,
  };
}

describe('focusPageHeading', () => {
  it('focuses the h1 without scrolling, making it programmatically focusable', () => {
    const h1 = el();
    const main = { ...el(), querySelector: (s) => (s === 'h1' ? h1 : null) };
    expect(focusPageHeading(main)).toBe(h1);
    expect(h1.attrs.tabindex).toBe('-1');
    expect(h1.focus).toHaveBeenCalledWith({ preventScroll: true });
  });

  it('keeps an existing tabindex', () => {
    const h1 = el({ tabindex: '0' });
    focusPageHeading({ ...el(), querySelector: () => h1 });
    expect(h1.attrs.tabindex).toBe('0');
  });

  it('falls back to the container when there is no h1 yet', () => {
    const main = { ...el(), querySelector: () => null };
    expect(focusPageHeading(main)).toBe(main);
    expect(main.focus).toHaveBeenCalled();
  });

  it('does nothing without a container', () => {
    expect(focusPageHeading(null)).toBeNull();
  });
});
