// @vitest-environment jsdom
// SPDX-License-Identifier: MPL-2.0

import { flushSync, mount, unmount } from 'svelte';
import { afterEach, expect, it } from 'vitest';
import ColumnEditor from './ColumnEditor.svelte';

const status = (id, color) => ({ id, name: id, color, category: 'todo' });
let editor;
afterEach(() => unmount(editor));
/** The colors of the dots of an editor with one column that has `status_ids`. */
function dotsOf(statuses, status_ids) {
  const board = { id: 'b', version: 1, columns: [{ id: 'c', name: 'Doing', status_ids, min_wip: null, max_wip: null, enforce: 'soft' }] };
  editor = mount(ColumnEditor, { target: document.body, props: { board, statuses, meta: { statuses }, onsaved: () => {} } });
  flushSync();
  return [...document.querySelectorAll('.dot')].map((dot) => dot.style.background);
}

it('shows only plain hex colors of statuses, on the board and beside it', () => {
  const dots = dotsOf([status('kept', '#12ab34'), status('odd', 'red'), status('loose', '#12ab34'), status('loose odd', 'red')], ['kept', 'odd']);
  expect(dots).toHaveLength(4);
  expect(dots.map((color) => color === 'rgb(18, 171, 52)')).toEqual([true, false, true, false]);
  expect(dots).not.toContain('red');
});

it('shows a status that it does not know faintly, not in a color like that of a real one', () => {
  expect(dotsOf([status('kept', '#12ab34')], ['kept', 'deleted'])).toEqual(['rgb(18, 171, 52)', 'var(--text-faint)']);
  expect(document.querySelector('.statuses').textContent).toContain('Unknown status');
});
