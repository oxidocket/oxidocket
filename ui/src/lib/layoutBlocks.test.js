// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import blocks from '../../../crates/oxidocket/tests/fixtures/markdown_blocks.json';
import { describe, expect, it } from 'vitest';
import { layoutAttrs, parseAroundBlocks, writeBlock } from './layoutBlocks.js';
import { renderMarkdown } from './markdown.js';
import { sortOrder } from './tableSort.js';

const { cases } = blocks;

/** A stand-in Markdown parser: knows fences' masks only, which is enough at the top level. */
const topLevel = (text) => ({ breaks: new Set([...text.matchAll(/^( {0,3})\*\*\*/gm)].map((m) => m.index + m[1].length)) });
const strip = ({ from, to, start, at, end, ...block }) => block;
const dom = (md, opts) => {
  const t = document.createElement('template');
  t.innerHTML = renderMarkdown(md, opts);
  return t.content;
};

describe('shared vectors', () => {
  const KINDS = { figure: 'figure.md-figure', file: 'div.md-file', table: 'div.md-table', columns: 'div.md-columns' };
  it.each(cases.map((c) => [c.name, c]))('%s', (_, c) => {
    const rendered = [...dom(c.markdown).querySelectorAll(Object.values(KINDS).join())].filter((el) => !el.parentElement?.closest('.md-column'));
    expect(rendered.map((el) => Object.keys(KINDS).find((k) => el.matches(KINDS[k])))).toEqual(c.blocks.map((b) => b.kind));
    if (c.name.includes('lists and quotes')) return; // needs a real parser
    const { blocks } = parseAroundBlocks(c.markdown, topLevel);
    expect(blocks.map(strip)).toEqual(c.blocks);
    if (blocks.length === 1) {
      const text = writeBlock(blocks[0]);
      if (c.canonical || !/^(before|text)/.test(c.markdown)) expect(text).toBe(c.canonical ?? c.markdown);
      expect(parseAroundBlocks(text, topLevel).blocks.map(strip)).toEqual(c.blocks);
    }
  });
});

describe('blocks in the reading view', () => {
  const id = '0197f0a2-1111-7abc-8def-0123456789ab';

  it('renders a figure with its caption, following the image rules', () => {
    const f = dom(':::figure{align=right width=50}\n![A <cat>](/x.png)\nTom, *asleep* <b>\n:::').querySelector('figure');
    expect([...f.classList]).toEqual(['md-figure', 'md-align-right', 'md-w-50']);
    expect(f.querySelector('img').getAttribute('alt')).toBe('A <cat>');
    expect(f.querySelector('figcaption').innerHTML).toBe('Tom, <em>asleep</em> &lt;b&gt;');
    const remote = ':::figure\n![x](https://img.example/x.png)\n:::';
    expect(dom(remote).querySelector('img')).toBeNull();
    expect(dom(remote).querySelector('figure a').textContent).toBe('Image: x (img.example)');
    expect(dom(remote, { remoteImages: true }).querySelector('figure img')).not.toBeNull();
    expect(dom(':::figure\n![x](javascript:alert)\n:::').querySelector('figure').innerHTML).toBe('x');
  });

  it('renders a file as a card that links to its content', () => {
    const card = dom(`::file[Q3 <report>.pdf]{ref=${id}}`).querySelector('.md-file a');
    expect(card.getAttribute('href')).toBe(`/api/v1/attachments/${id}/content`);
    expect(card.querySelector('.md-file-type').textContent).toBe('PDF');
    expect(card.querySelector('.md-file-name').textContent).toBe('Q3 <report>.pdf');
  });

  it('renders columns, with the definitions of the text around them', () => {
    const f = dom('::::columns\n:::column\n[a][x]\n:::\n:::column\n- b\n:::\n::::\n\n[x]: https://x.io');
    expect(f.querySelectorAll('.md-cols-2 > .md-column')).toHaveLength(2);
    expect(f.querySelector('.md-column a').getAttribute('href')).toBe('https://x.io');
    expect(f.querySelector('.md-column li').textContent).toBe('b');
  });

  it('sorts a table as saved and says so', () => {
    const f = dom(':::table{sort=2 dir=desc type=number}\n| n | v |\n|---|--:|\n| a | 9 |\n| b | |\n| c | 1,000 |\n| d | **10** |\n:::');
    expect([...f.querySelectorAll('tbody tr')].map((r) => r.cells[0].textContent)).toEqual(['c', 'd', 'a', 'b']);
    expect([...f.querySelectorAll('th')].map((h) => h.getAttribute('aria-sort'))).toEqual([null, 'descending']);
  });

  it('keeps paragraphs around a block, and lists apart', () => {
    const f = dom(`one\n::file[a]{ref=${id}}\ntwo\n\n- a\n::file[b]{ref=${id}}\n- c`);
    expect([...f.children].map((e) => e.tagName)).toEqual(['P', 'DIV', 'P', 'UL', 'DIV', 'UL']);
  });

  it('leaves blocks inside a list item’s code alone', () => {
    const f = dom('- a\n\n  ```\n  :::figure\n  ![a](/a.png)\n  :::\n  ```');
    expect(f.querySelector('figure')).toBeNull();
    expect(f.querySelector('pre').textContent).toContain(':::figure');
  });

  it('lets nobody write classes or attributes of their own', () => {
    const f = dom('<div class="md-file md-align-full" aria-sort="x">x</div>\n\n:::figure\n![x](/a.png "\\" class=\\"dialog")\n:::');
    expect(f.querySelectorAll('div')).toHaveLength(0);
    expect(f.querySelector('img').hasAttribute('class')).toBe(false);
  });

  it.each([
    ['open figures', ':::figure\n'.repeat(20000)],
    ['open columns', '::::columns\n:::column\n'.repeat(10000)],
    ['blocks in list code', '- a\n\n' + '  ```\n  :::figure\n  ![a](/a.png)\n  :::\n  ```\n'.repeat(500)],
    ['files', `::file[a]{ref=${id}}\n`.repeat(3500)],
    ['a long label', `::file[${'\\['.repeat(90000)}`],
    ['a long image', `:::figure\n![${'\\]'.repeat(90000)}\n:::`],
  ])('is quick for %s', (_, md) => {
    dom('warm :::figure up');
    const started = performance.now();
    dom(md);
    expect(performance.now() - started).toBeLessThan(1500);
  });
});

describe('sortOrder', () => {
  it('sorts text, numbers and dates, with empty cells last and ties in order', () => {
    expect(sortOrder(['b', '', 'A', 'a10', 'a9'], { dir: 'asc', type: 'text' })).toEqual([2, 4, 3, 0, 1]);
    expect(sortOrder(['$ 5', 'n/a', '−3', '5 %'], { dir: 'desc', type: 'number' })).toEqual([0, 3, 2, 1]);
    expect(sortOrder(['2026-03-01', 'soon', '2025-12-31'], { dir: 'asc', type: 'date' })).toEqual([2, 0, 1]);
  });
});

describe('layoutAttrs (attributes from pasted content)', () => {
  it('fills in defaults and refuses what the grammar refuses', () => {
    expect(layoutAttrs('figure', { width: '50' })).toMatchObject({ align: 'center' });
    expect(layoutAttrs('figure', { width: '51' })).toBeNull();
    expect(layoutAttrs('figure', { align: 'left} onclick=x' })).toBeNull();
    expect(layoutAttrs('file', { ref: 'https://evil.example' })).toBeNull();
    expect(layoutAttrs('table', { sort: null, dir: 'asc', type: 'text' })).not.toBeNull();
  });
});
