// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
import { flushSync, mount, unmount } from 'svelte';
import { expect, it, vi } from 'vitest';
import SourceArea from './SourceArea.svelte';

it('leaves nothing to do when it goes away right after the focus', () => {
  vi.useFakeTimers();
  const app = mount(SourceArea, { target: document.body, props: { value: 'a', id: 'x', rows: 3, project: 'OXI', placeholder: '', field: {}, onkey: () => false } });
  flushSync();
  const area = document.querySelector('textarea');
  area.focus();
  vi.runAllTimers();
  area.blur();
  unmount(app);
  // (As when a test file has ended.)
  vi.stubGlobal('document', undefined);
  expect(() => vi.runAllTimers()).not.toThrow();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});
