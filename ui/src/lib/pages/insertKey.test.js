// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { renderMarkdown } from '../markdown.js';
import { expectLinear } from '../testing.js';
import { endOf, linesOf, markdownOf, summaryOf } from '../../pages/selection.js';
import { insertKeys } from './insertKey.js';

function render(body) {
  const root = document.body.appendChild(document.createElement('div'));
  root.innerHTML = renderMarkdown(body);
  return root;
}
/** Select the nth `words` in the page as it reads. */
function select(root, words, nth = 0) {
  const nodes = [];
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  let text = '';
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    nodes.push([n, text.length]);
    text += n.nodeValue;
  }
  let at = -1;
  for (let i = 0; i <= nth; i++) at = text.indexOf(words, at + 1);
  if (at < 0) throw new Error(`no ${words}`);
  const spot = (offset, isEnd) => {
    const [node, start] = nodes.findLast(([, s]) => (isEnd ? s < offset : s <= offset));
    return [node, offset - start];
  };
  const range = document.createRange();
  range.setStart(...spot(at, false));
  range.setEnd(...spot(at + words.length, true));
  return range;
}
const insert = (body, words, nth) => {
  const root = render(body);
  return insertKeys(body, endOf(root, select(root, words, nth)), ['OXI-9']);
};

it('goes to the end when the words also stand where nobody reads them', () => {
  const root = render('![alpha](/x) alpha');
  expect(insertKeys('![alpha](/x) alpha', endOf(root, select(root, 'alpha')), ['OXI-9'])).toEqual({ body: '![alpha](/x) alpha\n\nOXI-9\n', there: false });
});
const FILE = '::file[report.pdf]{ref=0197f0a2-0000-4abc-8def-000000000001}';
const picture = (said) => `:::figure{width=50}\n![Alt](/api/v1/attachments/0197f0a2-0000-4abc-8def-000000000001/content)\n${said}\n:::`;
describe('files and columns', () => {
  it.each([
    ['the name of a file', `One\n\n${FILE}\n\nTwo`, 'report.pdf', `One\n\n${FILE}\n\nTwo\n\nOXI-9\n`],
    ['a caption', `One\n\n${picture('Said so')}\n\nTwo`, 'Said so', `One\n\n${picture('Said so OXI-9')}\n\nTwo`],
    ['words after a file', `One\n\n${FILE}\n\nTwo`, 'Two', `One\n\n${FILE}\n\nTwo OXI-9`],
    ['words in a column', '::::columns\n:::column\nLeft\n:::\n:::column\nRight\n:::\n::::', 'Left', '::::columns\n:::column\nLeft OXI-9\n:::\n:::column\nRight\n:::\n::::'],
  ])('stay whole: %s', (_, body, words, next) => {
    expect(insert(body, words).body).toBe(next);
  });
  it('a file is quoted by its name alone', () => {
    const [line] = linesOf(render(FILE));
    expect(line.plain).toBe('report.pdf');
    expect(line.md).toMatch(/^\[report\.pdf\]\(/);
  });
});
describe('the key goes after the words you selected', () => {
  it.each([
    ['Restart the server. Then wait.', 'Restart the server.', 0, 'Restart the server. OXI-9 Then wait.'],
    ['Restart the server. Then wait.', 'the server', 0, 'Restart the server OXI-9. Then wait.'],
    ['Restart the server', 'the serv', 0, 'Restart the server OXI-9'],
    ['a **bold word** b', 'bold word', 0, 'a **bold word** OXI-9 b'],
    ['see [the docs](https://x.io/a_b) now', 'the docs', 0, 'see [the docs](https://x.io/a_b) OXI-9 now'],
    ['see [the docs](https://x.io/a) now', 'see the docs now', 0, 'see [the docs](https://x.io/a) now OXI-9'],
    ['needs [approval by the board](/p/k7m2qx9a) first', 'approval by', 0, 'needs [approval by the board](/p/k7m2qx9a) OXI-9 first'],
    ['needs [approval by **the** board](/p/k7m2qx9a) first', 'needs approval by the', 0, 'needs [approval by **the** board](/p/k7m2qx9a) OXI-9 first'],
    ['run `make all now` first', 'make all', 0, 'run `make all now` OXI-9 first'],
    ['run `make all` first', 'make all', 0, 'run `make all` OXI-9 first'],
    ['one two\n\none two\n\none two', 'one two', 1, 'one two\n\none two OXI-9\n\none two'],
    ['- one\n- two\n', 'one', 0, '- one OXI-9\n- two\n'],
    ['| a | b |\n|---|---|\n| one | two |', 'two', 0, '| a | b |\n|---|---|\n| one | two OXI-9 |'],
    ['Größe — naïve café\r\n\r\nend', 'café', 0, 'Größe — naïve café OXI-9\r\n\r\nend'],
  ])('%j', (body, words, nth, next) => {
    expect(insert(body, words, nth)).toEqual({ body: next, there: true });
  });
  it.each([
    ['## A heading\n\ntext', 'A heading'],
    ['```\ncode here\n```\n\ntext', 'code here'],
  ])('or at the end, where it would be no chip: %j', (body, words) => {
    expect(insert(body, words)).toEqual({ body: `${body}\n\nOXI-9\n`, there: false });
  });
  it('or at the end, when the words are gone', () => {
    const root = render('some words');
    const place = endOf(root, select(root, 'words'));
    expect(insertKeys('All new', place, ['OXI-9', 'OXI-10'])).toEqual({ body: 'All new\n\nOXI-9 OXI-10\n', there: false });
  });
  it('takes chips for what was written', () => {
    const root = render('Fix OXI-4 today');
    root.querySelector('p').innerHTML = 'Fix <a class="ref ref-issue" data-issue="OXI-4">OXI-4 <span>Rotate today</span></a> today';
    const range = select(root, 'today', 1);
    expect(insertKeys('Fix OXI-4 today', endOf(root, range), ['OXI-9']).body).toBe('Fix OXI-4 today OXI-9');
  });
  it('in time proportional to the text', async () => {
    await expectLinear((n) => 'one two three four five\n\n'.repeat(n), (body) => insert(body, 'five', 3), 100);
  });
});

describe('what is quoted', () => {
  const all = (body) => {
    const root = render(body);
    const range = document.createRange();
    range.selectNodeContents(root);
    return linesOf(range.cloneContents());
  };
  it('keeps lists, links and code, and reads as the same text', () => {
    const body = 'First *line* with `code`\n\n- a [link](https://x.io/a)\n- b\n\n```js\nx = 1\n```';
    expect(markdownOf(all(body))).toBe('First line with `code`\n\n- a [link](https://x.io/a)\n- b\n\n```\nx = 1\n```');
  });
  it.each(['1\\. no list', '\\# no heading', '\\*stars\\* and \\_lines\\_', '\\<b>x\\</b>', '\\@ada', 'a \\| b', '\\- dash', '\\[x](y)', '\\`tick\\`'])('means nothing more than it says: %j', (body) => {
    const again = render(markdownOf(all(body)));
    expect(again.textContent.trim()).toBe(render(body).textContent.trim());
    expect(again.querySelector('ol, ul, h1, em, b, code, a')).toBeNull();
    expect(markdownOf(all(body))).not.toMatch(/(^|[^\\])@/);
  });
  it('is the key and the address, not what a chip shows for them', () => {
    const root = render('Fix OXI-4, see /p/k7m2qx9a');
    root.querySelector('p').innerHTML = `Fix <a class="ref" data-issue="OXI-4">OXI-4 <span>Rotate</span> <span>Done</span></a>, see <a class="ref" href="/p/k7m2qx9a" data-leads="k7m2qx9a" data-written="${location.origin}/p/k7m2qx9a"><svg></svg><span class="ref-title">Guide</span></a>`;
    const range = document.createRange();
    range.selectNodeContents(root);
    const lines = linesOf(range.cloneContents());
    expect(markdownOf(lines)).toBe(`Fix OXI-4, see ${location.origin}/p/k7m2qx9a`);
    expect(summaryOf(lines)).toBe(`Fix OXI-4, see ${location.origin}/p/k7m2qx9a`);
  });
  it('is short in the summary', () => {
    expect(summaryOf(all('First   line\n\nSecond'))).toBe('First line');
    const long = summaryOf(all('word '.repeat(60)));
    expect(long.length).toBeLessThanOrEqual(121);
    expect(long).toMatch(/word…$/);
  });
});
