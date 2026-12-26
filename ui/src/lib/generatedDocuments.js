// SPDX-License-Identifier: MPL-2.0

// Documents made of the pieces that are easy to read differently: the server
// must find every reference that a reader can follow, and every word that a
// reader sees (generatedDocuments.test.js).
import { renderMarkdown } from './markdown.js';

const PAGES = ['k7m2qx9a', 'p4x8w2nc', 'b3c4d5e6', 'q2w3r4t5'];

/** A small random number generator, so that a seed always gives the same document. */
export function random(seed) {
  let state = seed >>> 0;
  return (n) => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), state | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) % n;
  };
}

const LINKS = [(p) => `[a](/p/${p})`, (p) => `[a b](</p/${p}> "T")`, (p) => `[a](/p/${p} 'x ) y')`, (p) => `![a](/p/${p})`, (p) => `[https://x.io](/p/${p})`, (p) => `[\`c\`](/p/${p}#x)`, (p) => `**[a](/p/${p})**`, (p) => `[[b] c](/p/${p})`];
const INLINE = ['`', '``', '`x`', '\\`', 'word', '*', '(', ')', '[', ']', '|', '\\|', 'www.x.io', 'https://x.io/(a)', '<https://x.io>', '\\', '![', '](', '"', '<', '~~', 'end.'];
const STARTS = ['', '', '', '', '- ', '- ', '1. ', '2. ', '> ', '> ', '# ', '    ', '  ', '> - ', '- > '];
const LINES = ['', '', '', '---', '```', '~~~', '===', '| a | b |\n|---|---|', '|---|---|', '***', ':::figure\n![x](/x.png)\n:::', '::::columns\n:::column', ':::\n:::column', ':::\n::::', '[r]: /p/k7m2qx9a', '\t', '-'];

/** The document of a seed. */
export function generate(seed) {
  const pick = random(seed);
  const one = (list) => list[pick(list.length)];
  const lines = [];
  for (let n = 1 + pick(8); n > 0; n--) {
    if (pick(3) === 0) lines.push(one(LINES));
    else {
      const words = Array.from({ length: 1 + pick(5) }, () => (pick(3) === 0 ? one(LINKS)(one(PAGES)) : one(INLINE)));
      // A URL goes on to the next space, where parsers differ in what they take for its end.
      const glue = pick(4) ? ' ' : '';
      lines.push(one(STARTS) + words.map((w) => (/^(?:www|https)/.test(w) ? `${w} ` : w)).join(glue));
    }
  }
  // So that a definition that is read as one is used.
  return `${lines.join('\n')}\n\n[r]`;
}

const WORDS = ['a', 'b', ' ', ' ', '\n', '\n\n', '*', '**', '_', '~~', '`', '``', '[', ']', '[w](/x)', '![i](/y)', '[k]', '[w][k]', '[k][]', '\n\n[k]: /z\n\n', '\\', '&amp;', '&#65;', '<b>', '<', '>', '\n> ', '\n- ', '\n1. ', '\n- [x] ', '\n  ', '\n    ', '\n# ', '\n---\n', '\n===\n', '|', '\n\n| a | b |\n|-|-|\n| c | d |\n', '!', '(', ')', ':', '.', 'https://x.io/p ', '<https://x.io>', '\n```\n', '\n\n::file[n.pdf]{ref=0197f0a2-1111-7abc-8def-0123456789ab}\n\n', '\n:::figure{align=left}\n![z](/q)\nc\n:::\n'];

/** A short text of marks, for what a reader sees of them. */
export function generateWords(seed) {
  const pick = random(seed);
  return Array.from({ length: 2 + pick(9) }, () => WORDS[pick(WORDS.length)]).join('');
}

/** What a reader of `markdown` sees, on one line; of an image, what it says in place of itself. */
export function visibleText(markdown) {
  const t = document.createElement('template');
  t.innerHTML = renderMarkdown(markdown);
  t.content.querySelectorAll('.md-file-type').forEach((type) => type.remove());
  t.content.querySelectorAll('img').forEach((image) => image.replaceWith(image.alt));
  return t.content.textContent.replace(/\s+/g, ' ').trim();
}

/** The pages a reader of `markdown` can go to, or see an image from. */
export function liveReferences(markdown) {
  const t = document.createElement('template');
  t.innerHTML = renderMarkdown(markdown);
  const found = [...t.content.querySelectorAll('[href], [src]')].map((el) => /^\/p\/([a-z0-9]{8})(?:[?#]|$)/.exec(el.getAttribute('href') ?? el.getAttribute('src'))?.[1]);
  return [...new Set(found.filter(Boolean))].sort();
}
