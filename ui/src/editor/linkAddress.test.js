// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';
import { linkAddress, openLink } from './linkAddress.js';

describe('linkAddress', () => {
  it.each([
    ['', ''],
    [' https://example.com/a ', 'https://example.com/a'],
    ['example.com/a?b', 'https://example.com/a?b'],
    ['ada@example.com', 'mailto:ada@example.com'],
    ['/projects', '/projects'],
    ['#top', '#top'],
    ['javascript:alert(1)', null],
    ['data:text/html,x', null],
    ['two words', null],
    ['word', null],
  ])('%s → %s', (typed, address) => expect(linkAddress(typed)).toBe(address));
});

describe('openLink', () => {
  const open = vi.spyOn(window, 'open').mockReturnValue(null);
  afterEach(() => open.mockClear());
  it.each(['javascript:alert(1)', ' JaVaScRiPt:alert(1)', 'java\nscript:alert(1)', 'data:text/html,x', 'vbscript:x', 'blob:http://localhost/1'])('never opens %j', (href) => {
    openLink(href);
    expect(open).not.toHaveBeenCalled();
  });
  it.each([
    ['/p/k7m2qx9a', `${location.origin}/p/k7m2qx9a`],
    ['https://example.com/a', 'https://example.com/a'],
  ])('opens %s in a tab that knows nothing of this one', (href, address) => {
    openLink(href);
    expect(open.mock.calls).toEqual([[address, '_blank', 'noopener,noreferrer']]);
  });
});
