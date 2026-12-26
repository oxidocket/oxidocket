// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

// The random test is only as good as what it compares: each of these is a
// change that it must not let pass.
import { TextSelection } from '@milkdown/prose/state';
import { afterAll, beforeAll, expect, it } from 'vitest';
import { renderMarkdown } from '../lib/markdown.js';
import { strayed } from './outside.js';
import { seenIn, seenInHtml } from './readingView.js';
import { mountRich } from './rich.js';
import { fakeLayout } from './testing.js';

let rich;
beforeAll(async () => {
  fakeLayout();
  rich = await mountRich({ root: document.body, value: '', attributes: () => ({}), remoteImages: () => false, lookup: () => null, onkey: () => false, onselect: () => {}, onchange: () => {} });
});
afterAll(() => rich.destroy());

const parse = (markdown) => {
  rich.setMarkdown(markdown);
  return rich.view.state;
};
/** `before` with the caret in its last text, and what an edit there may not have made of it. */
const stray = (before, after, edit = { kind: 'action', what: 'bold' }) => {
  const { doc } = parse(after);
  const state = parse(before);
  return strayed({ ...edit, state: state.apply(state.tr.setSelection(TextSelection.atEnd(state.doc))) }, doc);
};

it.each([
  ['the box of another task', '- [ ] a\n- [ ] b', '- [x] a\n- [ ] b'],
  ['the kind of another list', '- a\n\nb', '1. a\n\nb'],
  ['a task that is none anymore', '- [ ] a\n\nb', '- a\n\nb'],
  ['the column of a saved sort', ':::table{sort=1}\n| a | b |\n|---|---|\n| 1 | 2 |\n:::\n\nb', ':::table{sort=2}\n| a | b |\n|---|---|\n| 1 | 2 |\n:::\n\nb'],
  ['the direction of a saved sort', ':::table{sort=1}\n| a |\n|---|\n| 1 |\n:::\n\nb', ':::table{sort=1 dir=desc}\n| a |\n|---|\n| 1 |\n:::\n\nb'],
])('notices %s', (_, before, after) => {
  expect(stray(before, before)).toBeNull();
  expect(stray(before, after)).not.toBeNull();
});

it('lets a click tick its own box only', () => {
  const [before, own, both] = ['- [ ] a\n- [ ] b', '- [x] a\n- [ ] b', '- [x] a\n- [x] b'];
  expect(stray(before, own, { kind: 'task', box: 3 })).toBeNull();
  expect(stray(before, both, { kind: 'task', box: 3 })).not.toBeNull();
});

const REF = '0b9f3c1e-6f0a-4c56-9a51-0d5f4f7b9a10';
it.each([
  ['the width of a figure', ':::figure{width=50}\n![a](/a.png)\n:::', ':::figure\n![a](/a.png)\n:::'],
  ['the side of a figure', ':::figure{align=left width=50}\n![a](/a.png)\n:::', ':::figure{width=50}\n![a](/a.png)\n:::'],
  ['the name of a file', `::file[a.pdf]{ref=${REF}}`, `::file[b.pdf]{ref=${REF}}`],
  ['the view of a file', `::file[a.pdf]{ref=${REF} view=preview}`, `::file[a.pdf]{ref=${REF}}`],
])('sees %s in the reading view', (_, one, other) => {
  const shown = JSON.stringify(seenIn(parse(one).doc));
  expect(JSON.stringify(seenInHtml(renderMarkdown(one)))).toBe(shown);
  expect(JSON.stringify(seenInHtml(renderMarkdown(other)))).not.toBe(shown);
});
