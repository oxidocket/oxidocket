// SPDX-License-Identifier: MPL-2.0

// Documents of the pieces that mean something by themselves (addresses,
// mentions, issue keys, page links) next to what the editor may spell anew.
import { random } from '../lib/generatedDocuments.js';

const LIVE = ['https://example.com/a', 'http://a.b/(x)', 'www.x.org/a_b', 'https://x.io/?a=1&b=2', 'https://x.io/~u/*x', 'ada@example.com', 'a_b@x-y.org', '@ada', '@bob_smith', '@a.b-c', '\\@grace', 'OXI-12', '[page](/p/k7m2qx9a)', '[a_b](/p/p4x8w2nc "T")', '[https://x.io](/p/k7m2qx9a)', '<https://x.io/b>', '![i](/a.png)', '[r]', '[t][r]'];
const PLAIN = ['word', 'two words', '*it*', '**bold**', '_it_', '`c`', '``a`b``', '~~no~~', 'snake_case', '2 * 3', '\\*', '\\_', '\\[x]', '\\<b', '&amp;', '&lt;', 'a <b>', '#5', '+1', '~', '[', ']', '(', ')', '!', '|', '\\|', ':', '"q"', '…', 'é'];
const GLUE = [' ', ' ', ' ', ' ', ' ', '', ', ', '. ', ')', '  ', '/', '.', '\n', '\n', '  \n', '  \n', '   \n', '\\\n', ' \\\n'];
const STARTS = ['', '', '', '', '', '# ', '- ', '1. ', '> ', '- [ ] '];

/** The document of a seed. */
export function generateEdited(seed) {
  const pick = random(seed);
  const one = (list) => list[pick(list.length)];
  const line = (glues) => {
    let out = '';
    for (let n = 1 + pick(5); n > 0; n--) out += one(pick(2) ? LIVE : PLAIN) + (n > 1 ? one(glues) : '');
    return out;
  };
  const blocks = Array.from({ length: 1 + pick(2) }, () => {
    if (pick(8) === 0) {
      const cell = () => line([' ', ' ', '', ', ']).replace(/(?<!\\)\|/g, '\\|');
      return `| ${cell()} | b |\n|---|---|\n| ${cell()} | ${cell()} |`;
    }
    if (pick(10) === 0) return `:::figure\n![i](/a.png)\n${line([' ', ' ', '', ', '])}\n:::`;
    const start = one(STARTS);
    const indent = start === '> ' ? '> ' : ' '.repeat(start === '- [ ] ' ? 2 : start === '# ' ? 0 : start.length);
    return start + line(start === '# ' ? [' ', '', ', '] : GLUE).replace(/\n/g, `\n${indent}`);
  });
  // Left out is what marked and the editor read differently from the start:
  // `[`, a link, a `\<` or a `\` line end straight after a web address, `_`
  // straight before `@` or after an email address, an escape straight before
  // one, `www.` in a word and `[r][`. And links side by side, which the
  // editor joins if they go to the same page.
  const text = blocks
    .join('\n\n')
    .replace(/((?:https?:\/\/|www\.)[^\s<]*?)(!?\[)/g, '$1 $2')
    .replace(/((?:https?:\/\/|www\.)[^\s<]*)\\([\n<])/g, '$1 \\$2')
    .replace(/(@[a-z-]+\.[a-z]+)_/g, '$1 _')
    .replace(/_(?=\\?@)/g, '_ ')
    .replace(/_(?=(?:a_b|ada)@)/g, '_ ')
    .replace(/(\S)(?=www\.)/g, '$1 ')
    .replace(/(b>)(?=<)/g, '$1 ')
    .replace(/([)\]])(?=\[)/g, (c, _, i, all) => (all.startsWith('[t][r]', i - 2) ? c : `${c} `));
  return `${text}\n\n[r]: /p/q2w3r4t5`;
}
