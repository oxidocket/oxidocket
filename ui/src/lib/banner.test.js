// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

import { afterEach, describe, expect, it, vi } from 'vitest';
import { renderBanner } from './banner.js';

afterEach(() => vi.restoreAllMocks());

describe('renderBanner', () => {
  it('leaves out images and keeps the rest', () => {
    expect(`${renderBanner('Hi ![a > b](/y.png "t") there **now**')}`).toBe('<p>Hi  there <strong>now</strong></p>\n');
    expect(`${renderBanner(':::figure\n![x](/x.png)\nCaption\n:::')}`).not.toContain('<img');
  });

  // Older browsers write a `<` in an attribute as it is.
  it('does not take words in a title for an image', () => {
    const written = Object.getOwnPropertyDescriptor(Element.prototype, 'innerHTML').get;
    vi.spyOn(Element.prototype, 'innerHTML', 'get').mockImplementation(function () {
      return written.call(this).replace(/"[^"]*"/g, (value) => value.replaceAll('&lt;', '<').replaceAll('&gt;', '>'));
    });
    const holder = document.createElement('template');
    holder.innerHTML = renderBanner(`[a](/a "<img '") and [b](/b "' >") ![c](/c.png)`);
    expect([...holder.content.querySelectorAll('a')].map((a) => [a.textContent, a.title])).toEqual([['a', "<img '"], ['b', "' >"]]);
    expect(holder.content.querySelector('img')).toBeNull();
    expect(holder.content.textContent.trim()).toBe('a and b');
  });
});
