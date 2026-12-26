// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { bareLinks, isBareLink, trimBack } from './bareLinks.js';
import { mentionNames } from './mentions.js';
import { expectLinear } from './testing.js';

const found = (text) => [...bareLinks(text)].map(({ start, end }) => text.slice(start, end));

describe('bareLinks', () => {
  it.each([
    ['ask ada@example.com, or grace.h+x@mail.example.org.', ['ada@example.com', 'grace.h+x@mail.example.org']],
    ['see https://x.example/a@b.c and www.y.example', ['https://x.example/a@b.c', 'www.y.example']],
    ['zoë@exämple.org 𝒳y@a.example', ['zoë@exämple.org', '𝒳y@a.example']],
    ['a@b a@b.c@d.e @x.y foo@ @', ['a@b.c']],
    ['<ada@example.com>', ['ada@example.com']],
    ['nothing here', []],
    // The reading view links none of these.
    ['https://über.de www.<b> https://**b** https:// http://-x', ['http://-x']],
  ])('%s', (text, links) => expect(found(text)).toEqual(links));

  it('knows a whole address', () => {
    expect(isBareLink('ada@example.com')).toBe(true);
    expect(isBareLink('ada@example.com!')).toBe(false);
    expect(isBareLink('')).toBe(false);
  });

  // Any of these took seconds when a pattern tried every character as a start.
  it.each([
    ['a word', (n) => 'a'.repeat(n)],
    ['words with underscores', (n) => '_a'.repeat(n / 2)],
    ['words with dots', (n) => 'a.'.repeat(n / 2)],
    ['addresses without an end', (n) => 'a@'.repeat(n / 2)],
    ['a name with a long tail', (n) => `@a${'.'.repeat(n)}`],
    ['code spans that never close', (n) => Array.from({ length: Math.sqrt(2 * n) }, (_, i) => '`'.repeat(i + 1)).join('a')],
  ])('reads %s once', async (_, make) => {
    await expectLinear(make, (text) => {
      [...bareLinks(text)].forEach(({ end }) => trimBack(text, end, '.'));
      mentionNames(text);
    }, 25_000);
  });
});
