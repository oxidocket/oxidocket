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
    expect(find('  TURNS green')).toEqual(['turns\n\ngreen']);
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

  it('finds letters however the file writes them, and marks the right ones', () => {
    // Chrome on a Mac writes ⽂ (a radical) for 文; ⻓ has no normal form in Unicode.
    const chinese = joinText([{ str: '第一 中⽂⽂本 ⻓⽇本語' }]);
    expect(find('中文文本', chinese)).toEqual(['中⽂⽂本']);
    expect(find('长日本語', chinese)).toEqual(['⻓⽇本語']);
    const accents = joinText([{ str: 're\u0301sume\u0301 and résumé, o\uFB03ce, ｶﾞ, \u1112\u1161\u11ab' }]);
    expect(find('résumé', accents)).toEqual(['re\u0301sume\u0301', 'résumé']);
    expect(find('re\u0301sume\u0301', accents)).toHaveLength(2);
    expect(find('office', accents)).toEqual(['o\uFB03ce']);
    expect(find('ガ', accents)).toEqual(['ｶﾞ']);
    expect(find('한', accents)).toEqual(['\u1112\u1161\u11ab']);
    expect(find('sum', accents)).toEqual(['sum', 'sum']);
  });

  it('finds words divided at a line end, with and without their hyphen', () => {
    const lines = (...all) => joinText(all.map((str) => ({ str, hasEOL: true })));
    const divided = lines('an inter-', 'national well-', 'known co\u00ADop\u00AD', 'eration, pre- and post');
    expect(find('international', divided)).toEqual(['inter-\nnational']);
    expect(find('inter-national', divided)).toEqual(['inter-\nnational']);
    // As someone copies it.
    expect(find('inter- national', divided)).toEqual(['inter-\nnational']);
    expect(find('well-known', divided)).toEqual(['well-\nknown']);
    expect(find('cooperation', divided)).toEqual(['co\u00ADop\u00AD\neration']);
    expect(find('pre- and', divided)).toEqual(['pre- and']);
    expect(find('preand', divided)).toEqual([]);
    expect(find('annational', lines('an', 'national'))).toEqual([]);
    // There are no spaces between these words, and so none at a line end.
    expect(find('中文文本', lines('中文', '文本'))).toEqual(['中文\n文本']);
  });

  it('says which pieces a hit covers', () => {
    const cover = (query) => piecesOf(page, lengths, hitsIn(page, readQuery(query), 0)[0]).map(({ piece, from, to }) => items[piece].str.slice(from, to));
    expect(cover('per turns green')).toEqual(['per ', 'turns', 'green']);
    expect(cover('green')).toEqual(['green']);
  });

  it('stops at a limit, and takes time in proportion to the text', async () => {
    const long = joinText([{ str: 'a '.repeat(5000) }]);
    expect(hitsIn(long, readQuery('a'), 0)).toHaveLength(MAX_HITS);
    await expectLinear((n) => joinText([{ str: 'e\u0301-\n'.repeat(n) }]), (text) => hitsIn(text, readQuery('eeeeb'), 0), 20_000);
    await expectLinear((n) => joinText([{ str: 'a '.repeat(n) }]), (text) => hitsIn(text, readQuery('a a a a b'), 0), 20_000);
  });
});
