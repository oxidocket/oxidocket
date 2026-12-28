// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from 'vitest';
import { findSection, linkHeadings, linkPages } from './headings.js';

let root;
const set = (html) => {
  root = document.createElement('div');
  root.innerHTML = html;
  document.body.replaceChildren(root);
};
beforeEach(() => set('<h1>Install</h1><h2>On <code>Linux</code></h2><h3>On Linux</h3><h2>!!!</h2>'));

describe('headings', () => {
  it('get a name for links, different for each', () => {
    expect(linkHeadings(root)).toEqual([
      { slug: 'install', text: 'Install', level: 1 },
      { slug: 'on-linux', text: 'On Linux', level: 2 },
      { slug: 'on-linux-2', text: 'On Linux', level: 3 },
      { slug: 'untitled', text: '!!!', level: 2 },
    ]);
  });
  it('stand below the title of the page', () => {
    linkHeadings(root);
    expect(root.querySelector('h1').getAttribute('aria-level')).toBe('2');
    expect(root.querySelector('h3').getAttribute('aria-level')).toBe('4');
    set('<h2>A</h2><h3>B</h3>');
    linkHeadings(root);
    expect(root.querySelector('h2').hasAttribute('aria-level')).toBe(false);
  });
  it('link to themselves, once', () => {
    linkHeadings(root);
    expect(linkHeadings(root).map((h) => h.text)).toEqual(['Install', 'On Linux', 'On Linux', '!!!']);
    expect(root.querySelectorAll('h1 a').length).toBe(1);
    expect(root.querySelector('h1 a').getAttribute('href')).toBe('#install');
    expect(root.querySelector('h1 a').getAttribute('aria-label')).toBe('Link to “Install”');
  });
  it('are found by the fragment of an address, encoded or not', () => {
    set('<h2>Größe</h2>');
    linkHeadings(root);
    expect(findSection(root, '#größe')).toBe(root.querySelector('h2'));
    expect(findSection(root, '#gr%C3%B6%C3%9Fe')).toBe(root.querySelector('h2'));
    for (const none of ['', '#', '#nope', '#%ff']) expect(findSection(root, none)).toBeNull();
  });
  it('never take a name the app uses itself', () => {
    set('<h2>main</h2>');
    linkHeadings(root);
    expect(document.getElementById('main')).toBeNull();
  });
});

describe('links to pages', () => {
  it('open here, all others in a new tab', () => {
    const at = (href) => `<a href="${href}" target="_blank" rel="noopener">x</a>`;
    set([`/p/k7m2qx9a`, `${location.origin}/projects/OXI/pages/a-k7m2qx9a#part`, 'https://example.com/p/k7m2qx9a', '/issues/OXI-1', '/api/v1/me'].map(at).join(''));
    linkPages(root);
    expect([...root.querySelectorAll('a')].map((a) => a.target)).toEqual(['', '', '_blank', '', '_blank']);
  });
});
