// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { isBareLink } from './bareLinks.js';
import { renderMarkdown } from './markdown.js';
import { chipsIn } from './referenceChips.js';
import { findIssueKeys, isAddressOf, issueInHref, pageInHref } from './references.js';
import { expectLinear } from './testing.js';

const keys = (text) => [...findIssueKeys(text)].map((k) => k.key);

describe('issue keys', () => {
  it('are whole words in capitals', () => {
    expect(keys('OXI-4, (OXI-5) and OXI-6.')).toEqual(['OXI-4', 'OXI-5', 'OXI-6']);
    expect(keys('oxi-4 xOXI-4 OXI-4x OXI-4_x x_OXI-4 O-4 OXI- OXI-0 TOOLONGAKEY-1 4XI-4')).toEqual([]);
    expect(keys('_OXI-4 OXI-5_ __OXI-6__')).toEqual(['OXI-4', 'OXI-5', 'OXI-6']);
    expect(keys('@team-OXI-4 @OXI-5')).toEqual([]);
    // As the server reads them: the last word before the hyphen counts.
    expect(keys('A-OXI-4 and OXI-4-2')).toEqual(['OXI-4', 'OXI-4']);
  });
  it('are the same with zeros in front', () => {
    expect([...findIssueKeys('see OXI-007')]).toEqual([{ start: 4, end: 11, key: 'OXI-7' }]);
  });
  it('are found in time that grows with the text', async () => {
    await expectLinear((n) => 'OXI-1A'.repeat(n), (text) => keys(text), 20_000);
    await expectLinear((n) => 'AB1-'.repeat(n), (text) => keys(text), 20_000);
    for (const part of ['_', 'A_', '_A-1', '@ab-A1-1 ', '1_']) await expectLinear((n) => part.repeat(n), (text) => keys(text), 20_000);
  });
});

describe('links to pages', () => {
  it('are judged by where a browser would go', () => {
    for (const href of ['/p/k7m2qx9a', '/p/k7m2qx9a?view=history#part', `${location.origin}/p/k7m2qx9a`, '/p/./k7m2qx9a', '/projects/OXI/pages/guides/install-k7m2qx9a', '/u/ada.l/notes-k7m2qx9a?view=history', `${location.origin}/u/ada/caf%C3%A9-k7m2qx9a/#part`]) expect(pageInHref(href), href).toBe('k7m2qx9a');
    for (const href of [null, '', '/p/', '/p/install', '/p/k7m2qx9a/x', 'https://other.example/p/k7m2qx9a', '//other.example/p/k7m2qx9a', '/\\other.example/p/k7m2qx9a', '/\t/other.example/p/k7m2qx9a', 'https://localhost:3000@other.example/p/k7m2qx9a', 'javascript:/p/k7m2qx9a', 'https://[', '/projects/OXI/pages/guides/install', '/projects/OXI/install-k7m2qx9a', 'https://other.example/u/ada/notes-k7m2qx9a'])
      expect(pageInHref(href), String(href)).toBeNull();
  });
});

describe('links to issues', () => {
  it('are the addresses of the screen that shows one', () => {
    for (const href of ['/issues/OXI-4', '/issues/OXI-004/', '/issues/OXI-4?tab=links#comment-1', `${location.origin}/issues/OXI-4`]) expect(issueInHref(href), href).toBe('OXI-4');
    for (const href of [null, '/issues', '/issues/oxi-4', '/issues/OXI-4x', '/issues/OXI-4/x', '/projects/OXI-4', '/issues/0197f0a2-1111-7abc-8def-0123456789ab', '/issues/a%20OXI-4', '/issues/@OXI-4', 'https://other.example/issues/OXI-4', 'https://ada@localhost:3000/issues/OXI-4'])
      expect(issueInHref(href), String(href)).toBeNull();
  });
  it('have no words but their address, or some', () => {
    expect(isAddressOf(`${location.origin}/issues/OXI-4`, 'OXI-4')).toBe(true);
    expect(isAddressOf('/issues/OXI-5', 'OXI-4')).toBe(false);
    expect(isAddressOf('OXI-4', 'OXI-4')).toBe(false);
  });
});

describe('the references in a rendered text', () => {
  const { cases } = JSON.parse(readFileSync(join(import.meta.dirname, '../../../crates/oxidocket/tests/fixtures/markdown_blocks.json'), 'utf8'));
  it.each(cases.map((c) => [c.name, c]))('are those of the server: %s', (_, { markdown, refs = {} }) => {
    const root = document.createElement('div');
    root.innerHTML = renderMarkdown(markdown);
    const found = chipsIn(root);
    expect([...found.pages].sort()).toEqual(refs.pages ?? []);
    // A key that is itself the text of a link stays that link. In an address it is none.
    const linked = [...root.querySelectorAll('a')].filter((a) => !isBareLink(a.textContent)).flatMap((a) => keys(a.textContent));
    expect([...found.issues, ...linked].sort()).toEqual(refs.issues ?? []);
  });
});

describe('files that are not there', () => {
  const FILE = '/api/v1/attachments/0197f0a2-1111-7abc-8def-0123456789ab/content';
  /** What is shown of `markdown` when the file is gone. */
  function shown(markdown) {
    const style = document.createElement('style');
    style.textContent = readFileSync(join(import.meta.dirname, '../styles/markdown.css'), 'utf8');
    const root = document.createElement('div');
    root.className = 'markdown';
    root.innerHTML = renderMarkdown(markdown);
    document.body.append(style, root);
    chipsIn(root).show({ issue: () => null, page: () => null, place: () => '', gone: () => true })();
    root.querySelectorAll('*').forEach((node) => getComputedStyle(node).display === 'none' && node.remove());
    const text = root.textContent.replace(/\s+/g, ' ').trim();
    style.remove();
    root.remove();
    return text;
  }
  it('are said once to be not available, also of an image in a link', () => {
    expect(shown(`[words](${FILE})`)).toBe('words (not available)');
    expect(shown(`![a](${FILE})`)).toBe('Image: a (not available)');
    expect(shown(`[![a](${FILE})](${FILE})`)).toBe('Image: a (not available)');
    expect(shown(`[![a](/b.png) words](${FILE})`)).toBe('words (not available)');
  });
});
