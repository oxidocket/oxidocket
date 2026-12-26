// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0
import { writeFileSync } from 'node:fs';
import { afterAll, beforeAll, expect, it } from 'vitest';
import { random } from '../lib/generatedDocuments.js';
import { mentionNames } from '../lib/mentions.js';
import { renderMarkdown } from '../lib/markdown.js';
import { generateEdited } from './editedBlocks.js';
import { mountRich } from './rich.js';
import { fakeLayout } from './testing.js';

// EDITED=30000 EDITED_FROM=100000 EDITED_OUT=/tmp/failed.json looks further.
const COUNT = Number(process.env.EDITED ?? 1500);
const FROM = Number(process.env.EDITED_FROM ?? 0);
let rich;
beforeAll(async () => {
  fakeLayout();
  document.body.innerHTML = '<div></div>';
  rich = await mountRich({ root: document.body.firstChild, value: '', attributes: () => ({}), remoteImages: () => false, lookup: () => null, onkey: () => false, onselect: () => {}, onchange: () => {} });
});
afterAll(() => rich.destroy());

/** What a reader sees and can follow, without the word that was added. */
const meaning = (markdown) => {
  const html = renderMarkdown(markdown, { mentions: (name) => ({ username: name }) });
  // Spaces beside a tag, and whether a list is loose, are not at stake here.
  return `${html.replace(/zqz/g, ' ').replace(/<\/?p>/g, ' ').replace(/\s+/g, ' ').replace(/ ?(<[^>]*>) ?/g, '$1').trim()}\n${mentionNames(markdown)}`;
};

/** Where a word can go without touching another: in a space, or at either end of a text. */
function places(doc) {
  const found = [];
  doc.descendants((node, pos) => {
    if (!node.isTextblock || node.type.spec.code) return;
    if (!node.content.size) return false;
    found.push([pos + 1, 'zqz '], [pos + 1 + node.content.size, ' zqz']);
    node.forEach((child, offset) => {
      if (child.isText && !child.marks.length) for (const m of child.text.matchAll(/(?<=\S) (?=\S)/g)) found.push([pos + 2 + offset + m.index, 'zqz ']);
    });
    return false;
  });
  return found;
}

/** `markdown` after a word was typed at the end of its last text. */
function typedAtEnd(markdown) {
  rich.setMarkdown(markdown);
  const { state } = rich.view;
  let at = 0;
  state.doc.descendants((node, pos) => void (node.isTextblock && (at = pos + 1 + node.content.size)));
  rich.view.dispatch(state.tr.insertText(' x', at));
  return rich.getMarkdown();
}

it.each([
  ['a break of spaces after an address', 'See https://example.com/a  \nnext'],
  ['one of more spaces', '`c` http://a.b/(x)   \nnext'],
  ['a backslash break', 'one\\\ntwo **b**\\\nthree'],
  ['an address in brackets before more text', '<https://x.io/b>.a b', '[https://x.io/b](https://x.io/b).a b x'],
  ['an address in brackets after another', 'http://a.b/c<https://x.io/b> b'],
  ['a `<` after an address', 'https://x.io/b<b c'],
  ['a `|` in an address in a table', '| a | b |\n| - | - |\n| https://x.io/a\\|b | c |', '| a | b |\n| - | - |\n| https://x.io/a\\|b | c x |'],
  ['a caption that starts like a list', ':::figure\n![i](/a.png)\n1. \\@grace, @ada, [a](/p/k7m2qx9a)\n:::', ':::figure\n![i](/a.png)\n1\\. \\@grace, @ada, [a](/p/k7m2qx9a) x\n:::'],
  ['a heading of two lines in a list', '- One\n  two\n  ---\n- c'],
  ['a rule in a list', '- ***\n- c'],
  ['the numbers of items that start with a block', '1. # a\n2. > b\n3. c'],
])('keeps %s', (_, markdown, expected = `${markdown} x`) => {
  expect(typedAtEnd(markdown)).toBe(expected);
});

it('writes a break after an address that was typed before a backslash break so that both stay', () => {
  rich.setMarkdown('one\\\ntwo');
  rich.view.dispatch(rich.view.state.tr.insertText('https://x.io/b', 1, 4));
  expect(rich.getMarkdown()).toBe('https://x.io/b  \ntwo');
});

it('changes nothing but what was typed', () => {
  const failed = [];
  for (let seed = FROM; seed < FROM + COUNT; seed++) {
    const markdown = generateEdited(seed);
    rich.setMarkdown(markdown);
    const all = places(rich.view.state.doc);
    if (!all.length) continue;
    const [at, word] = all[random(seed ^ 0x5bd1e995)(all.length)];
    rich.view.dispatch(rich.view.state.tr.insertText(word, at));
    const written = rich.getMarkdown();
    if (meaning(written) !== meaning(markdown)) failed.push({ seed, markdown, written, before: meaning(markdown), after: meaning(written) });
  }
  if (process.env.EDITED_OUT) writeFileSync(process.env.EDITED_OUT, JSON.stringify(failed));
  expect(failed.length ? [failed.length, ...failed.slice(0, 3)] : []).toEqual([]);
}, 600_000);
