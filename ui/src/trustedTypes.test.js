// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

// Everything that makes HTML or starts a worker, as under the server's CSP.
// The browser refuses some of it without a word that anyone sees, so each test
// looks at what is there in the end.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { reactive } from './components/__fixtures__/reactive.svelte.js';
import { allowedPolicies } from './lib/trustedTypes.testing.js';
import { fakeLayout } from './editor/testing.js';

// Before Svelte is loaded, which makes its policy then.
const { policies, refused } = await vi.hoisted(async () => (await import('./lib/trustedTypes.testing.js')).enforceTrustedTypes());
fakeLayout();

let shown;
function show(component, props) {
  shown = mount(component, { target: document.body, props });
  flushSync();
}
afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  document.body.replaceChildren();
  expect(refused.splice(0)).toEqual([]);
});

it('knows a string from HTML that a policy made', () => {
  expect(() => (document.body.innerHTML = '<b>a</b>')).toThrow('Trusted Types');
  expect(() => trustedTypes.createPolicy('another', {})).toThrow('Trusted Types');
  expect(refused.splice(0)).toHaveLength(2);
});

describe('under Trusted Types', () => {
  it('shows a text, also after it changed', async () => {
    const { default: Markdown } = await import('./issues/Markdown.svelte');
    const props = reactive({ source: '**bold** [a](/p/k7m2qx9a?x=1&amp;y=2 "T &amp; U")\n\n| a | b |\n|---|---|\n| 2 | x |\n| 1 | y |', references: false });
    show(Markdown, props);
    await expect.poll(() => document.querySelector('.md-grid th button svg path')).not.toBeNull();
    expect(document.querySelector('.markdown strong').textContent).toBe('bold');
    expect(document.querySelector('.markdown a').title).toBe('T & U');
    props.source = '<img src=x onerror=alert(1)> _new_';
    flushSync();
    expect(document.querySelector('.markdown em').textContent).toBe('new');
    expect(document.querySelector('.markdown').textContent).toContain('<img src=x');
    expect(document.querySelector('.markdown img')).toBeNull();
  });

  it('does not touch a text that reads the same as before', async () => {
    const { default: Markdown } = await import('./issues/Markdown.svelte');
    const props = reactive({ source: 'one', references: false });
    show(Markdown, props);
    const before = document.querySelector('.markdown p');
    props.source = 'one\n';
    flushSync();
    expect(document.querySelector('.markdown p')).toBe(before);
  });

  it('shows an announcement, also one that was empty', async () => {
    const { default: InstanceBanner } = await import('./components/InstanceBanner.svelte');
    const props = reactive({ preview: true, banner: { severity: 'info', message: '' } });
    show(InstanceBanner, props);
    await expect.poll(() => document.querySelector('.msg')).not.toBeNull();
    for (const [message, words] of [['Hi **all** ![i](/i.png)', 'Hi all'], ['', ''], ['Bye', 'Bye']]) {
      props.banner = { severity: 'info', message };
      flushSync();
      expect(document.querySelector('.msg').textContent.trim()).toBe(words);
    }
  });

  it('does not touch an announcement that reads the same as before', async () => {
    const { default: InstanceBanner } = await import('./components/InstanceBanner.svelte');
    const props = reactive({ preview: true, banner: { severity: 'info', message: '[one](/a)' } });
    show(InstanceBanner, props);
    await expect.poll(() => document.querySelector('.msg a')).not.toBeNull();
    const link = document.querySelector('.msg a');
    link.focus();
    // As after any change of the settings: all of the instance is read again.
    for (const message of ['[one](/a)', '[one](/a)\n']) {
      props.banner = { severity: 'warning', message };
      flushSync();
    }
    expect(document.querySelector('.banner.warning .msg a')).toBe(link);
    expect(document.activeElement).toBe(link);
  });

  it('does not draw the same icon again', async () => {
    const { default: Icon } = await import('./components/Icon.svelte');
    const props = reactive({ name: 'no such icon' });
    show(Icon, props);
    const before = document.querySelector('svg.icon').firstElementChild;
    for (const name of ['nor this one', 'dot']) {
      props.name = name;
      flushSync();
    }
    expect(document.querySelector('svg.icon').firstElementChild).toBe(before);
    props.name = 'page';
    flushSync();
    expect(document.querySelector('svg.icon').firstElementChild).not.toBe(before);
  });

  it('makes nothing of a name that no icon has', async () => {
    const { iconMarkup } = await import('./components/markup.js');
    for (const name of ['<img src=x>', 'toString', '']) expect(String(iconMarkup('x-unknown', name))).toBe('');
  });

  it('draws icons and the logo', async () => {
    const [{ default: Icon }, { default: Logo }, { pageIcon }] = await Promise.all([import('./components/Icon.svelte'), import('./components/Logo.svelte'), import('./lib/referenceChips.js')]);
    show(Icon, { name: 'no such icon' });
    expect(document.querySelector('svg.icon').children).not.toHaveLength(0);
    unmount(shown);
    show(Logo, {});
    expect(document.querySelector('.mark svg path')).not.toBeNull();
    expect(document.querySelector('.mark title')).toBeNull();
    expect(pageIcon().querySelector('svg path').namespaceURI).toBe('http://www.w3.org/2000/svg');
  });

  it('reads what is pasted', async () => {
    const [{ mountRich }, { paste }, { takePictures }] = await Promise.all([import('./editor/rich.js'), import('./editor/randomEdits.js'), import('./uploads/fromClipboard.js')]);
    const rich = await mountRich({ root: document.body, value: '', attributes: () => ({}), remoteImages: () => false, lookup: () => null, onkey: () => false, onselect: () => {}, onchange: () => {} });
    paste(rich.view, { 'text/html': `<p onclick="alert(1)">See <a href="${location.origin}/p/k7m2qx9a">this <b>page</b></a></p><table><tr><td>1</td><td>2</td></tr></table>` });
    expect(rich.getMarkdown()).toContain('[this **page**](/p/k7m2qx9a)');
    expect(rich.getMarkdown()).toMatch(/\| 1 +\| 2 +\|/);
    rich.destroy();
    expect(takePictures('<p>a<img src="file:///a.png"></p>', () => 'id')).toMatchObject({ lost: 1, html: expect.stringContaining('<p>a</p>') });
  });

  it('adds the keys of new issues to a page', async () => {
    const { insertKeys } = await import('./lib/pages/insertKey.js');
    expect(insertKeys('Some words here.', { text: 'Some words here.', end: 10 }, ['OXI-1'])).toMatchObject({ body: expect.stringContaining('OXI-1'), there: true });
  });

  it('starts workers of ours, and no others', async () => {
    const { startWorker } = await import('./lib/workers.js');
    for (const [name, file] of [['place', 'placeWorker'], ['reader', 'pdfReader.worker'], ['painter', 'pdfPainter.worker']]) expect(startWorker(name).address).toContain(file);
    for (const name of ['/api/v1/attachments/1/content', 'toString']) expect(() => startWorker(name)).toThrow();
  });
});

it('made every policy that the server allows', () => {
  expect(policies.toSorted()).toEqual(allowedPolicies().toSorted());
});
