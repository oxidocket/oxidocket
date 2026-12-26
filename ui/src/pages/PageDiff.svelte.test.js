// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { afterEach, expect, it } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import PageDiff from './PageDiff.svelte';

let component;
const show = (from, to) => {
  component = mount(PageDiff, { target: document.body, props: { from: { title: 'T', body: '', ...from }, to: { title: 'T', body: '', ...to } } });
  flushSync();
};
afterEach(() => {
  unmount(component);
  document.body.innerHTML = '';
});
const texts = (tag) => [...document.querySelectorAll(tag)].map((e) => e.textContent.trim());

it('marks the words that changed, and says so to screen readers', () => {
  show({ title: 'Old name', body: 'It takes a minute.' }, { title: 'New name', body: 'It takes a second.' });
  expect(document.querySelector('[role=status]').textContent).toMatch(/^Title changed\. 1 line changed/);
  expect(texts('del')).toEqual(['removed: Old', 'removed: minute']);
  expect(texts('ins')).toEqual(['added: New', 'added: second']);
});

it('folds what stayed the same, and unfolds it', () => {
  const lines = Array.from({ length: 40 }, (_, i) => `Line ${i}`);
  show({ body: lines.join('\n') }, { body: [...lines, 'The end'].join('\n') });
  const fold = document.querySelector('button');
  expect(fold.textContent).toBe('Show 37 unchanged lines');
  expect(document.body.textContent).not.toContain('Line 5');
  fold.click();
  flushSync();
  expect(document.body.textContent).toContain('Line 5');
});

it('shows markup as text', () => {
  show({ body: '' }, { body: '<img src=x onerror=alert(1)>' });
  expect(document.querySelector('img')).toBeNull();
  expect(texts('ins')).toEqual(['Added: <img src=x onerror=alert(1)>']);
});
