// SPDX-License-Identifier: MPL-2.0

import { beforeEach, describe, expect, it } from 'vitest';
import { boardCommands, boardHref, lastBoard, lastBoardAnywhere, rememberBoard } from './links.js';

function memory() {
  const m = new Map();
  return { getItem: (k) => m.get(k) ?? null, setItem: (k, v) => m.set(k, String(v)), removeItem: (k) => m.delete(k) };
}

describe('board links', () => {
  beforeEach(() => {
    globalThis.localStorage = memory();
  });

  it('builds board URLs', () => {
    expect(boardHref('OXI')).toBe('/projects/OXI/boards');
    expect(boardHref('OXI', 'b1')).toBe('/projects/OXI/boards/b1');
    expect(boardHref('OXI', 'b1', 'backlog')).toBe('/projects/OXI/boards/b1/backlog');
  });

  it('remembers the last board per project, and overall', () => {
    expect(lastBoard('oxi')).toBeNull();
    expect(lastBoardAnywhere()).toBeNull();
    rememberBoard('OXI', 'b1');
    rememberBoard('MOB', 'b2');
    expect(lastBoard('oxi')).toBe('b1');
    expect(lastBoardAnywhere()).toEqual({ project: 'MOB', board: 'b2' });
  });

  it('copes with storage being unavailable', () => {
    globalThis.localStorage = { getItem: () => { throw new Error('blocked'); }, setItem: () => { throw new Error('blocked'); } };
    expect(() => rememberBoard('OXI', 'b1')).not.toThrow();
    expect(lastBoard('OXI')).toBeNull();
  });

  it('offers a palette command per board, except the one showing', () => {
    const go = [];
    const cmds = boardCommands('OXI', [{ id: 'b1', name: 'Team', kind: 'kanban' }, { id: 'b2', name: 'Sprints', kind: 'scrum' }], 'b1', (href) => go.push(href));
    expect(cmds.map((c) => c.title)).toEqual(['Go to board Sprints']);
    expect(cmds[0]).toMatchObject({ id: 'board-go-b2', icon: 'flag', group: 'Navigation' });
    cmds[0].run();
    expect(go).toEqual(['/projects/OXI/boards/b2']);
  });
});
