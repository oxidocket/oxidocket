// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { isHeavy, mapDenseDelimiters } from './denseText.js';

const escape = (text) => mapDenseDelimiters(text, (c) => `\\${c}`);

describe('mapDenseDelimiters', () => {
  it('leaves ordinary text as it is', () => {
    const text = 'some *text* with `code`\n- [a](b)\n';
    expect(escape(text)).toBe(text);
  });
  it('counts one paragraph, item or heading at a time', () => {
    const line = '*a* '.repeat(100);
    for (const text of [`${line}\n\n${line}`, `- ${line}\n- ${line}`, `# ${line}\n${line}`]) expect(escape(text)).toBe(text);
    expect(escape(`${line}\n${line}`)).not.toContain(' *a');
  });
  it('leaves the list marker, code and what is escaped already alone', () => {
    expect(escape(`* ${'_a'.repeat(301)}`)).toBe(`* ${'\\_a'.repeat(301)}`);
    expect(escape('\\_a'.repeat(400))).toBe('\\_a'.repeat(400));
    const code = `~~~\n${'_a'.repeat(400)}\n~~~`;
    expect(escape(code)).toBe(code);
  });
  it('treats brackets apart from emphasis', () => {
    const out = escape(`*a* ${'['.repeat(1001)}`);
    expect(out).toBe(`*a* ${'\\['.repeat(1001)}`);
  });
});

describe('isHeavy', () => {
  it.each([
    ['a long word', 'a'.repeat(200_000)],
    ['long prose', 'Some *words* and [a](/b), `c`, www.x.example.\n\n'.repeat(1500)],
    ['a table with links', '| [a](/b) | `c` |\n'.repeat(4000)],
    ['a long code block', `\`\`\`\n${'x = a[1];\n'.repeat(400)}\`\`\`\n`],
  ])('is not: %s', (_, text) => expect(isHeavy(text)).toBe(false));
  it.each([
    ['lines', 'a\n'.repeat(5001)],
    ['addresses', 'www.a.example\n\n'.repeat(2400) + 'a@b.example '.repeat(3000)],
    ['special characters', '\\*<a'.repeat(2000)],
    ['quotes in quotes', `${'> '.repeat(17)}a`],
    ['lists in lists', `${' '.repeat(65)}- a`],
  ])('is: too many %s', (_, text) => expect(isHeavy(text)).toBe(true));
});
