// SPDX-License-Identifier: MPL-2.0
import { expect, it } from 'vitest';
import { contentUrl } from '../lib/attachments.js';
import { filesAsText } from './fileText.js';

const A = '0197f0a2-1111-4abc-8def-0123456789ab';
const image = { id: A, name: 'a.png', isImage: true };
const file = { id: A, name: 'r [1]|2.pdf', isImage: false };
const IMAGE = `![](${contentUrl(A)})`;
const FILE = `::file[r \\[1\\]|2.pdf]{ref=${A}}`;

it.each([
  ['', '', `${IMAGE}\n\n${FILE}\n`],
  ['Some text', '', `\n\n${IMAGE}\n\n${FILE}\n`],
  ['Some text\n', 'more', `\n${IMAGE}\n\n${FILE}\n\n`],
  ['Some text\n\n', '\n\nmore', `${IMAGE}\n\n${FILE}`],
  ['Some', ' text', `\n\n${IMAGE}\n\n${FILE}\n\n`],
])('puts blocks between %j and %j', (before, after, text) => {
  expect(filesAsText([image, file], before, after)).toBe(text);
});
it.each([
  ['- ', ''],
  ['x\n1. one', ' '],
  ['> ', ''],
  ['| a | ', ''],
  ['- a\n  b', ' '],
])('stays in the line after %j', (before, space) => {
  expect(filesAsText([image, file], before, '')).toBe(`${space}${IMAGE} [r \\[1\\]\\|2.pdf](${contentUrl(A)})`);
});
