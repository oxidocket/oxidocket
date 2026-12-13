// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { baseCommands, projectCommand } from './commands.js';
import { findPrefixConflicts } from '../lib/keymap.js';
import { ISSUE_KEYS } from '../lib/issueKeys.js';

describe('shortcut registry', () => {
  it('has no binding that shadows another (e.g. `c` swallowing `c p`)', () => {
    const bindings = [...baseCommands().filter((c) => c.keys), ...Object.entries(ISSUE_KEYS).filter(([k]) => k !== 'create').map(([, keys]) => ({ keys }))];
    expect(findPrefixConflicts(bindings)).toEqual([]);
  });

  it('binds g b to go to a board', () => {
    expect(baseCommands().find((c) => c.keys === 'g b')?.id).toBe('go-board');
  });

  it('binds c to create an issue', () => {
    expect(baseCommands().find((c) => c.keys === ISSUE_KEYS.create)?.id).toBe('new-issue');
  });
});

describe('project commands', () => {
  it('finds archived projects too, marked as archived', () => {
    expect(projectCommand({ id: 'p1', key: 'OXI', name: 'OxiDocket' })).toMatchObject({ title: 'OxiDocket', hint: 'OXI', keywords: 'OXI' });
    expect(projectCommand({ id: 'p2', key: 'OLD', name: 'Old work', is_archived: true })).toMatchObject({ title: 'Old work', hint: 'OLD · archived', keywords: 'OLD archived' });
  });
});
