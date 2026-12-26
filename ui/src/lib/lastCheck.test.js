// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

// The last step of renderMarkdown checks the addresses again. All steps before
// it are right as far as we know, so here one of them is not.
import { expect, it, vi } from 'vitest';
import { renderMarkdown } from './markdown.js';

const spoil = vi.hoisted(() => ({ with: '' }));
vi.mock(import('./mentions.js'), async (original) => ({
  ...(await original()),
  linkMentions: (dom) => {
    for (const el of dom.querySelectorAll('a')) el.setAttribute('href', spoil.with);
    for (const el of dom.querySelectorAll('img')) el.setAttribute('src', spoil.with);
  },
}));

const left = (remoteImages) => {
  const holder = document.createElement('template');
  holder.innerHTML = renderMarkdown('![a](/a.png) [b](/b)', { remoteImages, mentions: () => null });
  return [holder.content.querySelector('img').getAttribute('src'), holder.content.querySelector('a').getAttribute('href')];
};

it.each(['//evil.test/x.png', '/\u202e/evil.test/x.png', '/\t/evil.test', '/\\evil.test', 'javascript:alert(1)', 'https://a@evil.test/', ' /a.png'])('takes away an address that became %j on the way', (address) => {
  spoil.with = address;
  expect(left(false)).toEqual([null, null]);
  expect(left(true)).toEqual([null, null]);
});
it('takes away a remote image nobody allowed', () => {
  spoil.with = 'https://img.example/x.png';
  expect(left(false)).toEqual([null, 'https://img.example/x.png']);
  expect(left(true)).toEqual(['https://img.example/x.png', 'https://img.example/x.png']);
});
