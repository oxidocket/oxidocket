// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { linkAddress } from './linkAddress.js';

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
