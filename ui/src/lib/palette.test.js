import { describe, expect, it } from 'vitest';
import { searchCommands, pushRecent } from './palette.js';

const cmds = [
  { id: 'go-home', title: 'Go to home', group: 'Navigation' },
  { id: 'go-projects', title: 'Go to projects', group: 'Navigation' },
  { id: 'new-token', title: 'Create API token', group: 'Actions', keywords: 'pat personal access' },
  { id: 'theme-light', title: 'Use light theme', group: 'Theme' },
  { id: 'project-1', title: 'Platform', group: 'Projects', hint: 'PLAT', keywords: 'PLAT' },
  { id: 'project-2', title: 'Payments', group: 'Projects', hint: 'PAY', keywords: 'PAY' },
];

describe('searchCommands', () => {
  it('with no query, lists recents first then groups in order', () => {
    const sections = searchCommands('', cmds, ['theme-light']);
    expect(sections[0]).toEqual({ group: 'Recent', items: [expect.objectContaining({ command: cmds[3] })] });
    expect(sections.map((s) => s.group)).toEqual(['Recent', 'Navigation', 'Actions', 'Projects']);
    // a recent item is not duplicated in its group
    expect(sections.flatMap((s) => s.items).filter((i) => i.command.id === 'theme-light')).toHaveLength(1);
  });

  it('ignores recents that no longer exist', () => {
    expect(searchCommands('', cmds, ['gone'])[0].group).toBe('Navigation');
  });

  it('with a query, returns one ranked section with highlight indices', () => {
    const [section] = searchCommands('proj', cmds, []);
    expect(section.group).toBe('Results');
    expect(section.items[0].command.id).toBe('go-projects');
    expect(section.items[0].indices).toEqual([6, 7, 8, 9]);
  });

  it('matches keywords and project keys', () => {
    expect(searchCommands('pat', cmds, [])[0].items[0].command.id).toBe('new-token');
    expect(searchCommands('pay', cmds, [])[0].items[0].command.id).toBe('project-2');
  });

  it('boosts recently used commands among similar matches', () => {
    const withoutRecent = searchCommands('p', cmds, [])[0].items.map((i) => i.command.id);
    const withRecent = searchCommands('p', cmds, ['project-2'])[0].items.map((i) => i.command.id);
    expect(withRecent.indexOf('project-2')).toBeLessThan(withoutRecent.indexOf('project-2'));
  });

  it('applies per-command weights so app actions beat raw endpoints', () => {
    const withApi = [...cmds, { id: 'api-1', title: 'GET /me/tokens', group: 'API', weight: -3 }];
    const ids = searchCommands('tok', withApi, [])[0].items.map((i) => i.command.id);
    expect(ids.indexOf('new-token')).toBeLessThan(ids.indexOf('api-1'));
  });

  it('returns no sections when nothing matches', () => {
    expect(searchCommands('zzzz', cmds, [])).toEqual([]);
  });

  it('caps the number of results', () => {
    const many = Array.from({ length: 80 }, (_, i) => ({ id: `c${i}`, title: `Item ${i}`, group: 'X' }));
    expect(searchCommands('item', many, [])[0].items.length).toBe(50);
  });
});

describe('pushRecent', () => {
  it('moves the id to the front, dedupes and caps', () => {
    expect(pushRecent(['a', 'b', 'c'], 'b')).toEqual(['b', 'a', 'c']);
    expect(pushRecent(['a', 'b', 'c', 'd', 'e'], 'z')).toEqual(['z', 'a', 'b', 'c', 'd']);
  });
});
