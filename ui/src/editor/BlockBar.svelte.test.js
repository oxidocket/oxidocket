// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, expect, it, vi } from 'vitest';
import BlockBar from './BlockBar.svelte';

let mounted;
afterEach(async () => {
  await unmount(mounted);
  document.body.replaceChildren();
});

/** A figure half as wide as its room of 800 pixels, whose edge is dragged to the right by `by`. */
function drag(align, by, end = 'pointerup') {
  const onaction = vi.fn();
  const block = { kind: 'figure', alone: true, align, width: 50, alt: 'x', view: null, hasCaption: false, columns: null };
  const spot = { top: 0, left: 0, width: 400, height: 100, room: 800, bar: { top: 0, left: 0 } };
  mounted = mount(BlockBar, { target: document.body, props: { block, spot, onaction, onask() {}, onleave() {} } });
  flushSync();
  const edge = document.querySelector('.edge');
  edge.setPointerCapture = () => {};
  const fire = (type, clientX) => (edge.dispatchEvent(new MouseEvent(type, { bubbles: true, clientX })), flushSync());
  fire('pointerdown', 100);
  fire('pointermove', 100 + by);
  const shown = document.querySelector('.outline')?.textContent;
  fire(end, 100 + by);
  expect(document.querySelector('.outline')).toBeNull();
  return { shown, asked: onaction.mock.calls };
}

it.each([
  ['left', 200, '75%', 75],
  // It grows on both sides, so the edge stays under the pointer.
  ['center', 100, '75%', 75],
  ['right', -200, '75%', 75],
])('sets the width of a block by its edge: %s', (align, by, shown, width) => {
  expect(drag(align, by)).toEqual({ shown, asked: [['set', { width }]] });
});
it('changes nothing when the drag is broken off', () => {
  expect(drag('left', 200, 'pointercancel').asked).toEqual([]);
});
