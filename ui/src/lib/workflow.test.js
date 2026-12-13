// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { allPairs, gridMove, isAllowed, toggleTransition, workflowBody, workflowIssues, sameWorkflow } from './workflow.js';

const S = [
  { id: 'todo', name: 'To Do' },
  { id: 'doing', name: 'In Progress' },
  { id: 'done', name: 'Done' },
];
const t = (from, to) => ({ from_status_id: from, to_status_id: to });

describe('workflow transitions', () => {
  it('lists every move between different statuses (the start of a restricted workflow)', () => {
    expect(allPairs(S)).toEqual([t('todo', 'doing'), t('todo', 'done'), t('doing', 'todo'), t('doing', 'done'), t('done', 'todo'), t('done', 'doing')]);
  });

  it('knows which moves are allowed, and toggles one without touching the others', () => {
    const list = [t('todo', 'doing')];
    expect(isAllowed(list, 'todo', 'doing')).toBe(true);
    expect(isAllowed(list, 'doing', 'todo')).toBe(false);
    expect(toggleTransition(list, 'doing', 'done')).toEqual([t('todo', 'doing'), t('doing', 'done')]);
    expect(toggleTransition(list, 'todo', 'doing')).toEqual([]);
    expect(list).toEqual([t('todo', 'doing')]);
  });

  it('builds the PUT body: no transitions when any move is allowed', () => {
    expect(workflowBody({ restricted: false, transitions: [t('todo', 'doing')] })).toEqual({ restricted: false, transitions: [] });
    expect(workflowBody({ restricted: true, transitions: [t('todo', 'doing')] })).toEqual({ restricted: true, transitions: [t('todo', 'doing')] });
  });

  it('compares drafts regardless of order', () => {
    expect(sameWorkflow({ restricted: true, transitions: [t('a', 'b'), t('b', 'c')] }, { restricted: true, transitions: [t('b', 'c'), t('a', 'b')] })).toBe(true);
    expect(sameWorkflow({ restricted: true, transitions: [] }, { restricted: false, transitions: [] })).toBe(false);
    expect(sameWorkflow({ restricted: false, transitions: [t('a', 'b')] }, { restricted: false, transitions: [] })).toBe(true);
  });

  it('warns about statuses issues cannot reach or cannot leave', () => {
    expect(workflowIssues(S, { restricted: false, transitions: [] })).toEqual([]);
    expect(workflowIssues(S, { restricted: true, transitions: [t('todo', 'doing'), t('doing', 'todo')] })).toEqual([
      'Nothing moves into Done.',
      'Issues in Done can’t move anywhere.',
    ]);
    // A done status may be final.
    expect(workflowIssues([S[0], { ...S[2], category: 'done' }], { restricted: true, transitions: [t('todo', 'done')] })).toEqual([]);
    // The first status is where new issues start: it needs no way in.
    expect(workflowIssues(S, { restricted: true, transitions: [t('todo', 'doing'), t('doing', 'done'), t('done', 'doing')] })).toEqual([]);
  });
});

describe('matrix keyboard', () => {
  // 3 statuses: cells (r, c) with r !== c; the diagonal has no checkbox.
  it('moves with the arrows, skipping the diagonal and stopping at the edges', () => {
    expect(gridMove(3, [0, 1], 'ArrowRight')).toEqual([0, 2]);
    expect(gridMove(3, [0, 2], 'ArrowRight')).toEqual([0, 2]);
    expect(gridMove(3, [1, 0], 'ArrowRight')).toEqual([1, 2]);
    expect(gridMove(3, [1, 2], 'ArrowLeft')).toEqual([1, 0]);
    expect(gridMove(3, [0, 1], 'ArrowDown')).toEqual([2, 1]);
    expect(gridMove(3, [2, 1], 'ArrowUp')).toEqual([0, 1]);
    expect(gridMove(3, [0, 2], 'ArrowUp')).toEqual([0, 2]);
  });
  it('jumps to the ends of a row with Home and End', () => {
    expect(gridMove(3, [0, 2], 'Home')).toEqual([0, 1]);
    expect(gridMove(3, [2, 0], 'End')).toEqual([2, 1]);
    expect(gridMove(3, [1, 0], 'Tab')).toBeNull();
  });
});
