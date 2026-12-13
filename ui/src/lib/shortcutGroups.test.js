// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { helpGroups } from './shortcutGroups.js';

const base = [
  { id: 'palette', title: 'Open command palette', group: 'General', keys: 'mod+k' },
  { id: 'go-home', title: 'Go to home', group: 'Navigation', keys: 'g h' },
  { id: 'no-keys', title: 'Palette only', group: 'General' },
];
const extras = [{ title: 'Close a dialog or menu', keys: 'escape', group: 'In lists and menus' }];

describe('keyboard help groups', () => {
  it('puts the keys of the current page first', () => {
    const context = [
      { id: 'board-move', title: 'Pick up the card, then drop it', group: 'Board', keys: 'space' },
      { id: 'board-select', title: 'Select the card', group: 'Board', keys: 'x' },
      { id: 'board-density', title: 'Show compact cards', group: 'Board' },
    ];
    const groups = helpGroups(context, base, extras);
    expect(groups.map((g) => g.name)).toEqual(['Board', 'General', 'Navigation', 'In lists and menus']);
    expect(groups[0].current).toBe(true);
    expect(groups[1].current).toBe(false);
    expect(groups[0].commands.map((c) => c.keys)).toEqual(['space', 'x']);
  });

  it('lists only general groups where the page has no keys of its own', () => {
    const groups = helpGroups([], base, extras);
    expect(groups.map((g) => g.name)).toEqual(['General', 'Navigation', 'In lists and menus']);
    expect(groups.every((g) => !g.current)).toBe(true);
  });

  it('lets the page override a base command with the same id', () => {
    const context = [{ id: 'palette', title: 'Open the board palette', group: 'Board', keys: 'mod+k' }];
    const groups = helpGroups(context, base, extras);
    expect(groups[0].commands[0].title).toBe('Open the board palette');
    expect(groups.find((g) => g.name === 'General')?.commands.map((c) => c.id)).toBeUndefined();
  });
});

describe('help for what you may do', () => {
  it('leaves out keys marked help: false (bound, but not yours to use here)', () => {
    const ctx = [{ id: 'issue-status', title: 'Change status', group: 'Open issue', keys: 's', help: false }, { id: 'issue-copy', title: 'Copy link', group: 'Open issue', keys: 'y' }];
    const base = [{ id: 'new-issue', title: 'Create issue', group: 'Actions', keys: 'c', help: false }];
    expect(helpGroups(ctx, base).map((g) => [g.name, g.commands.map((c) => c.keys)])).toEqual([['Open issue', ['y']]]);
  });
});
