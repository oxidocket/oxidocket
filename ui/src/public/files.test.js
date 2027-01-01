// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { expect, it } from 'vitest';
import { renderMarkdown } from '../lib/markdown.js';
import { publicAddress, publicFileIn } from './files.js';

const ID = '0197a1b2-0000-7000-8000-000000000001';
const GONE = '0197a1b2-0000-7000-8000-000000000002';
const files = [{ id: ID, available: true }, { id: GONE, available: false }];
const show = (text) => {
  const box = document.createElement('div');
  box.innerHTML = renderMarkdown(text, { address: publicAddress(files) });
  return box;
};
const own = (id) => `/api/v1/attachments/${id}/content`;

it('gives visitors the files at their own address, wherever a text has them', () => {
  const box = show(`![a](${own(ID)}) [b](${own(ID)}) [c](${location.origin}${own(ID)})\n\n::file[d.pdf]{ref=${ID} view=card}`);
  const found = [...box.querySelectorAll('[src], [href]')].map((e) => e.getAttribute('src') ?? e.getAttribute('href'));
  expect(found).toEqual(Array(4).fill(`/api/v1/public/attachments/${ID}/content`));
  expect(publicFileIn(found[0])).toBe(ID);
});
it('has no link to a file that they do not get, and leaves other links alone', () => {
  const box = show(`[gone](${own(GONE)}) [page](/p/k7m2qx9a) [site](https://example.org/)`);
  expect([...box.querySelectorAll('a[href]')].map((a) => a.getAttribute('href'))).toEqual(['/p/k7m2qx9a', 'https://example.org/']);
  expect(box.textContent).toContain('gone');
});
it('never lets an address through that would not be allowed', () => {
  const box = document.createElement('div');
  box.innerHTML = renderMarkdown('[x](https://example.org/)', { address: () => 'javascript:alert(1)' });
  expect(box.querySelector('[href]')).toBeNull();
});
