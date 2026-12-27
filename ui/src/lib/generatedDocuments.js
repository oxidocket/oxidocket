// SPDX-License-Identifier: MPL-2.0

// Documents made of the pieces that are easy to read differently: the server
// must find every reference that a reader can follow, and every word that a
// reader sees (generatedDocuments.test.js).
import { Lexer } from 'marked';
import { isBareLink } from './bareLinks.js';
import { renderMarkdown } from './markdown.js';
import { chipsIn } from './referenceChips.js';
import { findIssueKeys, issueInHref, pageInHref } from './references.js';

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
  const found = [...t.content.querySelectorAll('[href], [src]')].map((el) => pageInHref(el.getAttribute('href') ?? el.getAttribute('src')));
  return [...new Set(found.filter(Boolean))].sort();
}

const MARKS = ['*', '**', '***', '_', '__', '___', '~~', '`', '``'];
const PUNCTUATION = [...'!"#$%&\'()*+,-./:;<=>?@[\\]^_`{|}~'];
const BESIDE = [...PUNCTUATION, ...PUNCTUATION.map((c) => `\\${c}`), ' ', ' ', ' ', 'a', '1', 'é', '看', '😀', '\u00a0', '\u202e', '&amp;', '&#64;', '&#95;', '&commat;', 'x@', 'x_', '_x', '/x/', '[w](/x)', '![i](/y.png)', '<https://x.io>', ' https://x.io/?q='];
const AROUND = [...LINES, '\t\t', '- - - ', '- '.repeat(18), '> '.repeat(18), '::file[n.pdf]{ref=0197f0a2-1111-7abc-8def-0123456789ab}', '::file[n.pdf]', ':::figure\n![x](/x.png)\n', ':::table\n| a | b |\n|---|---|\n| c | d |\n:::', ':::', '<div>', '</div>', '<!-- x', '-->', '```js', '    '];
const BEFORE = [...STARTS, '      ', '        ', '\t', '| ', '[r]: ', '[r]: /x ', '[r]: /x "', '- [ ] ', '## '];

/** Hands out keys, names and short ids that come once in a text, so that each is also a place in it. */
function candidates() {
  let n = 0;
  return { key: () => `OXI-${++n}`, name: () => `@ada${++n}`, page: () => `k7m2q${String(1000 + ++n).slice(1).replace(/[01]/g, (d) => 'xz'[d])}` };
}

/** A key and a name with each punctuation, and in each kind of emphasis: `[markdown]`. */
export function besideMarks() {
  const texts = [];
  for (const make of ['key', 'name'])
    for (const c of BESIDE.filter((c) => c !== ' ')) {
      for (const [before, after] of [[c, ''], ['', c], [c, c], [`w${c}`, ''], ['', `${c}w`], [`${c}_`, '_'], ['_', `_${c}`]]) texts.push(`w ${before}${candidates()[make]()}${after} w`);
    }
  for (const make of ['key', 'name']) for (const a of MARKS) for (const b of ['', ...MARKS]) texts.push(`${a}${b}${candidates()[make]()}${b}${a}`, `w${a}${b}${candidates()[make]()}${b}${a}w`, `w ${a}${candidates()[make]()}${b} w`);
  return texts;
}

/** Addresses of pages and issues here and on servers that look like this one, in each way to write a link. */
export function addresses() {
  const { host, origin } = location;
  const servers = ['', origin, origin.toUpperCase(), `https://${host}`, `${origin}1`, `http://${host.split(':')[0]}.evil.example:3000`, `http://ada:pw@${host}`, `${origin}@evil.example`, `http://evil.example/${origin}`];
  const next = candidates();
  const ways = [(a) => `[a](${a})`, (a) => `[a](<${a}#x> "T")`, (a) => `<${a}>`, (a) => `see ${a}, or`, (a) => `(${a}?view=x).`, (a) => `**${a}**`, (a) => `![a](${a})`, (a) => `- a\n\n  [r]: ${a}\n\n  [r]`, (a) => `    ${a}`, (a) => `\`${a}\``];
  const paths = [() => `/p/${next.page()}`, () => `/projects/OPS/pages/a/caf%C3%A9-${next.page()}`, () => `/u/bea.l/n-${next.page()}`, () => `/issues/${next.key()}`];
  const all = paths.flatMap((path) => servers.flatMap((server) => ways.map((way) => way(server + path()))));
  // What is no link for its user or password is text, with a key in it.
  return all.filter((text) => !/^<.*@.*\/issues\//.test(text));
}

/** The document of a seed, about keys, names and links to pages. */
export function generateReferences(seed) {
  const pick = random(seed);
  const one = (list) => list[pick(list.length)];
  const next = candidates();
  const word = () => {
    const what = pick(8);
    // An address goes on to the next space.
    if (what === 0) return one(INLINE).replace(/^www/, ' $&');
    if (what === 1) return one(BESIDE);
    if (what === 2) return one(LINKS)(next.page());
    if (what === 3) return `[${one(['', 'a ', '`'])}${pick(2) ? next.key() : next.name()}](/x)`;
    const mark = pick(2) ? one(MARKS) : '';
    return `${pick(3) ? '' : one(BESIDE)}${mark}${pick(2) ? next.key() : next.name()}${pick(8) ? mark : ''}${pick(3) ? '' : one(BESIDE)}`;
  };
  let text = '';
  for (let n = 1 + pick(8); n > 0; n--) {
    text += pick(3) ? one(BEFORE) + Array.from({ length: 1 + pick(4) }, word).join(pick(4) ? ' ' : '') : one(AROUND);
    text += pick(12) ? '\n' : one(['\r', '\r\n']);
  }
  return `${text}\n${next.key()} ${next.name()}`;
}

/** The document of a seed: lists as people write them, with ordinary words, and text and code after them. */
export function generateLists(seed) {
  const pick = random(seed);
  const one = (list) => list[pick(list.length)];
  const next = candidates();
  const words = () => Array.from({ length: 1 + pick(4) }, () => (pick(4) ? one(['get', 'the branch', 'then', 'run:', '(not the old one)', 'Done.', 'see', 'a, b']) : pick(2) ? next.key() : next.name())).join(' ');
  const step = one(['  ', '  ', '    ', '    ', '   ', '\t']);
  const bullet = one(['- ', '- ', '* ', '1. ', '- [ ] ']);
  const quote = pick(8) ? '' : '> ';
  let level = 0;
  const lines = Array.from({ length: 3 + pick(9) }, () => {
    const what = pick(10);
    if (what < 4) {
      level = pick(3) ? Math.min(level + pick(2), 4) : pick(level + 1);
      return step.repeat(level) + bullet + words();
    }
    if (what < 6) return '';
    if (what === 6) return words();
    if (what === 7) return `\n${one(['    ', '\t', '      ', '        '])}git checkout ${next.key()} # ${next.name()}`;
    if (what === 8) return one(['', ' ', '  ']) + step.repeat(level + pick(2)) + words();
    return `${step.repeat(level)}${' '.repeat(bullet.length)}${words()}`;
  });
  return `${lines.join('\n').replace(/^/gm, quote)}\n\n${next.key()} ${next.name()}`;
}

const written = (text) => [...text.matchAll(/OXI-\d+|@ada\d+/g)].map(([word]) => word);

/**
 * What a reader of `markdown` can follow, if all of it is there: people by
 * `@name`, tickets by their key or address, pages by the short id in their address. `words`: the keys in
 * the words of a link or an image, which lead where that does. `code`: what
 * stands in code.
 */
export function referencesIn(markdown) {
  const root = document.createElement('div');
  root.innerHTML = renderMarkdown(markdown, { mentions: (name) => ({ username: name }) });
  const { issues, pages } = chipsIn(root);
  // An image can lead there too.
  for (const image of root.querySelectorAll('img')) {
    pages.add(pageInHref(image.getAttribute('src')));
    issues.add(issueInHref(image.getAttribute('src')));
  }
  const code = [...root.querySelectorAll('code')].flatMap((node) => written(node.textContent));
  root.querySelectorAll('code').forEach((node) => node.replaceWith('`'));
  const links = [...root.querySelectorAll('a')].map((a) => a.textContent).filter((text) => !isBareLink(text));
  const words = [...links, ...[...root.querySelectorAll('img')].map((image) => image.alt)].flatMap((text) => [...findIssueKeys(text)].map(({ key }) => key));
  const sorted = (list) => [...new Set(list)].sort();
  return {
    mentions: sorted([...root.querySelectorAll('.mention')].map((chip) => chip.textContent.toLowerCase())),
    issues: sorted([...issues].filter(Boolean)),
    pages: sorted([...pages].filter(Boolean)),
    words: sorted(words),
    code: sorted(code),
  };
}

const pad = (indents, texts) => indents.flatMap((n) => texts.map((text) => ' '.repeat(n) + text));
const WIDE = [0, 2, 3, 4, 6, 8];
const LAST = pad(WIDE, ['see OXI-1']);

/**
 * All texts of a few kinds of lines: for each place in the text the lines that
 * can stand there. `more` adds places; the tests take the small ones.
 */
export function everyList(more = 0) {
  const lines = ['', ...pad(WIDE, ['- a', '1. a', 'text', '```'])];
  const few = ['', '- a', '  - a', 'text', '      text', '-    a', '      3. a', '  ```', '> text', '> - a', '>       text', '>   ```', '> ', '| a | b |', '|---|---|', '> | a | b |'];
  const others = ['', '\t', '     -|-', '- a', 'a', '# a', '---', '===', '-', '<div>', '<b>', '[a]: /x', '        10. a', '| - |', '|---|---|', '> - ---', '> \ta', '  2) ~~~', '   -\ta'];
  const repeat = (list, n) => Array.from({ length: n }, () => list);
  return [
    [['- a', '1. a', '  - a', '   10. a', '-', '-    a'], ...repeat(lines, 2 + more), LAST],
    ...[few, others].map((lines) => [...repeat(lines, 3 + more), LAST]),
  ];
}

/** The text number `n` of those that `places` make: the last place changes first. */
export function textOf(places, n) {
  const lines = [];
  for (let i = places.length - 1; i >= 0; i--) {
    lines.unshift(places[i][n % places[i].length]);
    n = Math.floor(n / places[i].length);
  }
  return lines.join('\n');
}

export const howMany = (places) => places.reduce((n, lines) => n * lines.length, 1);

/** Whether the reading view shows the last line, `see OXI-1`, as code. */
export function endsInCode(markdown) {
  const inCode = (tokens) => tokens.some((t) => (t.type === 'code' ? t.text.includes('OXI-1') : inCode(t.items ?? t.tokens ?? [])));
  const lexer = new Lexer();
  return inCode(lexer.blockTokens(markdown, lexer.tokens));
}

/** `endsInCode` for the texts `from` to `to`, one bit each, the lowest first. */
export function codeBits(places, from = 0, to = howMany(places)) {
  const bits = new Uint8Array(Math.ceil((to - from) / 8));
  for (let n = from; n < to; n++) if (endsInCode(textOf(places, n))) bits[(n - from) >> 3] |= 1 << (n - from) % 8;
  return bits;
}
