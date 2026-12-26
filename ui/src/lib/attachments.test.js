// SPDX-License-Identifier: MPL-2.0
import { describe, expect, it } from 'vitest';
import { contentUrl, disposition, fileIds, newFileId, renamedFiles, replaceIds, sizeText, withoutFiles } from './attachments.js';
import { expectLinear } from './testing.js';

const A = '0197f0a2-1111-4abc-8def-0123456789ab';
const B = '0197f0a2-2222-4abc-8def-0123456789ab';
const url = contentUrl;

describe('ids', () => {
  it('makes an id without a secure context', () => {
    expect(newFileId()).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
    expect(newFileId()).not.toBe(newFileId());
  });
  it('finds each file a text names once, whatever the case', () => {
    expect(fileIds(`![a](${url(A)}) ::file[x]{ref=${B}}\n${url(A.toUpperCase())}`)).toEqual([A, B]);
    expect(fileIds(`${A} and /p/k7m2qx9a`)).toEqual([]);
  });
  it('replaces ids only where they name a file', () => {
    expect(replaceIds(`![a](${url(A)}) ${A} {ref=${A}}`, new Map([[A, B]]))).toBe(`![a](${url(B)}) ${A} {ref=${B}}`);
  });
});

describe('withoutFiles', () => {
  const gone = (text) => withoutFiles(text, [A]);
  it('leaves a text alone that has none of them', () => {
    const text = `a\r\n\r\n\r\n![x](${url(B)})  \n`;
    expect(gone(text)).toBe(text);
  });
  it('takes out every form a file has', () => {
    expect(gone(`a\n\n![](${url(A)})\n\nb`)).toBe('a\n\nb');
    expect(gone(`a\n\n::file[r [1\\].pdf]{ref=${A} view=preview}\n\nb`)).toBe('a\n\nb');
    expect(gone(`see ![a \\] b](${url(A)} "t \\" u") there`)).toBe('see  there');
    expect(gone(`- one [r.pdf](${url(A)})\n- two`)).toBe('- one \n- two');
    expect(gone(`![](${url(A)})`)).toBe('');
    expect(gone(`a\r\n\r\n![](${url(A)})\r\n\r\nb\r\n`)).toBe('a\r\n\r\nb\r\n');
    expect(gone(`![](${url(A)}) ![k](${url(B)})`)).toBe(` ![k](${url(B)})`);
  });
  it('keeps the caption of a figure as text', () => {
    expect(gone(`a\n\n:::figure{align=right width=50}\n![x](${url(A)})\nThe *new* hall\n:::\n\nb`)).toBe('a\n\nThe *new* hall\n\nb');
    expect(gone(`a\n\n:::figure\n![x](${url(A)})\n:::\n\nb`)).toBe('a\n\nb');
  });
  it('never leaves the id behind, however the text was changed', () => {
    for (const text of [`![x](${url(A)}`, `x ${url(A)} y`, `::file[]{ref=${A}`, `<${url(A)}>`, `[a](${url(A)}?x=1#y)`, `[l]: ${url(A)}`, `:::figure\n![x](${url(A)})\nno end`]) {
      expect(gone(text)).not.toContain(A);
    }
  });
  it('takes time in proportion to the text', async () => {
    await expectLinear((n) => `${'[!['.repeat(n)}${url(A)}${'](('.repeat(n)}\n`, gone, 1000);
    await expectLinear((n) => `![x](${url(A)})\n:::figure\n`.repeat(n), gone, 1000);
    await expectLinear((n) => `:::figure\n![x](${url(A)})\nno end\n`.repeat(n), gone, 1000);
    await expectLinear((n) => `${':::figure\n'.repeat(n)}![x](${url(A)})\n${'word\n'.repeat(n)}`, gone, 1000);
  });
});

describe('renamedFiles', () => {
  const moved = (now, mine) => renamedFiles(`a ![x](${url(A)}) b`, now, mine);
  it('gives a draft the ids that a move gave the text', () => {
    expect(moved(`a ![x](${url(B)}) b`, `new words ![x](${url(A)})`)).toBe(`new words ![x](${url(B)})`);
  });
  it('is null when more than the ids changed, or nothing did', () => {
    expect(moved(`a ![x](${url(B)}) c`, 'm')).toBe(null);
    expect(moved(`a ![x](${url(A)}) b`, 'm')).toBe(null);
  });
  it('is null when one file became two', () => {
    expect(renamedFiles(`${url(A)} ${url(A)}`, `${url(A)} ${url(B)}`, 'm')).toBe(null);
  });
});

it('sends any name in a header', () => {
  expect(disposition('Größe (1)\'s "é".png')).toBe("attachment; filename*=UTF-8''Gr%C3%B6%C3%9Fe%20%281%29%27s%20%22%C3%A9%22.png");
  // Half a character, as some systems have in names.
  expect(disposition('a\ud800.png')).toBe("attachment; filename*=UTF-8''a%EF%BF%BD.png");
});

it('says sizes as people do', () => {
  expect([0, 900, 2048, 6_500_000, 25 * 2 ** 20, 3.2 * 2 ** 30].map(sizeText)).toEqual(['0 bytes', '900 bytes', '2 KB', '6.2 MB', '25 MB', '3.2 GB']);
});
