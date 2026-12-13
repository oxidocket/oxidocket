// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { addColumn, columnErrors, isDirty, layoutOf, mapStatus, moveColumn, removeColumn, toPayload, unmapped, updateColumn, validate } from './columns.js';

const board = {
  version: 3,
  columns: [
    { id: 'c1', name: 'To Do', status_ids: ['s1'], min_wip: null, max_wip: null, enforce: 'soft' },
    { id: 'c2', name: 'Doing', status_ids: ['s2', 's3'], min_wip: 1, max_wip: 4, enforce: 'hard' },
  ],
};
const statuses = [{ id: 's1' }, { id: 's2' }, { id: 's3' }, { id: 's4' }];

describe('column editor', () => {
  it('edits a copy of the layout and knows when it changed', () => {
    const l = layoutOf(board);
    expect(l.map((c) => c.name)).toEqual(['To Do', 'Doing']);
    expect(isDirty(l, board)).toBe(false);
    expect(isDirty(updateColumn(l, 0, { name: 'Backlog' }), board)).toBe(true);
  });

  it('adds, reorders and removes columns; removed statuses become unmapped', () => {
    let l = addColumn(layoutOf(board), 'Review');
    expect(l.map((c) => c.name)).toEqual(['To Do', 'Doing', 'Review']);
    expect(l[2]).toMatchObject({ id: null, status_ids: [], enforce: 'soft' });
    expect(l[2].key).toBeTruthy();
    l = moveColumn(l, 2, -1);
    expect(l.map((c) => c.name)).toEqual(['To Do', 'Review', 'Doing']);
    expect(moveColumn(l, 0, -1)).toBe(l);
    l = removeColumn(l, 2);
    expect(unmapped(l, statuses).map((s) => s.id)).toEqual(['s2', 's3', 's4']);
  });

  it('maps a status to one column at most', () => {
    let l = mapStatus(layoutOf(board), 's2', l0(board, 0));
    expect(l[0].status_ids).toEqual(['s1', 's2']);
    expect(l[1].status_ids).toEqual(['s3']);
    l = mapStatus(l, 's1', null);
    expect(l[0].status_ids).toEqual(['s2']);
    expect(unmapped(l, statuses).map((s) => s.id)).toEqual(['s1', 's4']);
  });

  it('validates like the server', () => {
    expect(validate([])).toEqual({ columns: ['Keep at least one column'] });
    const l = updateColumn(updateColumn(layoutOf(board), 0, { name: '  ' }), 1, { min_wip: 5, max_wip: 2 });
    expect(validate(l)).toEqual({ 0: { name: 'Name the column' }, 1: { min_wip: 'The minimum is above the maximum' } });
    expect(validate(updateColumn(layoutOf(board), 1, { max_wip: 0 }))).toEqual({ 1: { max_wip: 'At least 1' } });
    expect(validate(layoutOf(board))).toEqual({});
  });

  it('builds the request, and maps the server field errors back to columns', () => {
    const l = moveColumn(addColumn(layoutOf(board), ' Done '), 2, -2);
    expect(toPayload(l)).toEqual({
      columns: [
        { name: 'Done', status_ids: [], min_wip: null, max_wip: null, enforce: 'soft' },
        { id: 'c1', name: 'To Do', status_ids: ['s1'], min_wip: null, max_wip: null, enforce: 'soft' },
        { id: 'c2', name: 'Doing', status_ids: ['s2', 's3'], min_wip: 1, max_wip: 4, enforce: 'hard' },
      ],
    });
    expect(columnErrors({ 'columns[1].name': ['too long'], 'columns[0].status_ids': ['a status can be in only one column'], columns: ['give 1-30 columns'] })).toEqual({
      0: { status_ids: 'a status can be in only one column' },
      1: { name: 'too long' },
      columns: ['give 1-30 columns'],
    });
  });
});

function l0(b, i) {
  return layoutOf(b)[i].key;
}
