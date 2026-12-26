// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { expectLinear } from '../lib/testing.js';
import { hitsIn, joinText, MAX_HITS, piecesOf, readQuery } from './findText.js';

const items = [{ str: 'Copper ', hasEOL: false }, { str: 'turns', hasEOL: true }, { str: '', hasEOL: true }, { str: 'green. COPPER?', hasEOL: false }];
const page = joinText(items);
const lengths = items.map((i) => i.str.length);
const find = (query, text = page) => hitsIn(text, readQuery(query), 0).map((h) => text.text.slice(h.from, h.to));

describe('finding text', () => {
  it('ignores case, line ends and how the text is cut into pieces', () => {
    expect(find('copper')).toEqual(['Copper', 'COPPER']);
    expect(find('  TURNS green')).toEqual(['turns  green']);
    expect(find('per tur')).toEqual(['per tur']);
    expect(find('gold')).toEqual([]);
  });

  it('takes signs as they are, and nothing for an empty query', () => {
    expect(find('copper?')).toEqual(['COPPER?']);
    expect(find('.')).toEqual(['.']);
    expect(readQuery(' \n')).toBeNull();
    expect(find('a-b/c{1}', joinText([{ str: 'a-b/c{1}' }]))).toEqual(['a-b/c{1}']);
  });

  it('keeps its place after letters that get longer in lower case', () => {
    expect(find('ada', joinText([{ str: 'İİİ Ada' }]))).toEqual(['Ada']);
  });

  it('says which pieces a hit covers', () => {
    const cover = (query) => piecesOf(page, lengths, hitsIn(page, readQuery(query), 0)[0]).map(({ piece, from, to }) => items[piece].str.slice(from, to));
    expect(cover('per turns green')).toEqual(['per ', 'turns', 'green']);
    expect(cover('green')).toEqual(['green']);
  });

  it('stops at a limit, and takes time in proportion to the text', async () => {
    const long = joinText([{ str: 'a '.repeat(5000) }]);
    expect(hitsIn(long, readQuery('a'), 0)).toHaveLength(MAX_HITS);
    await expectLinear((n) => joinText([{ str: 'a '.repeat(n) }]), (text) => hitsIn(text, readQuery('a a a a b'), 0), 20_000);
  });
});
