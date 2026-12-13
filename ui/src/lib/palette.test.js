// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { searchCommands, pushRecent, withSynonyms } from './palette.js';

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

  describe('ignores loose matches (validator cases)', () => {
    const real = [
      ...cmds,
      { id: 'project-oxi', title: 'OxiDocket', group: 'Projects', hint: 'OXI', keywords: 'OXI' },
      { id: 'api-createToken', title: 'POST /me/tokens', group: 'API', weight: -3, keywords: 'Create a personal access token. The plaintext token is returned once. createToken tokens' },
      { id: 'api-logout', title: 'POST /auth/logout', group: 'API', weight: -3, keywords: 'Sign out and clear the session cookie. logout auth' },
      { id: 'theme-dark', title: 'Use dark theme', group: 'Theme', keywords: 'appearance colour color mode' },
    ];
    const ids = (q) => (searchCommands(q, real, [])[0]?.items ?? []).map((i) => i.command.id);

    it('oxi finds the project, not a token endpoint via its summary letters', () => {
      expect(ids('oxi')).toContain('project-oxi');
      expect(ids('oxi')).not.toContain('api-createToken');
    });
    it('dark finds the theme, not logout via "and clear ... cookie"', () => {
      expect(ids('dark')[0]).toBe('theme-dark');
      expect(ids('dark')).not.toContain('api-logout');
    });
    it('summary words still match as word prefixes', () => {
      expect(ids('session cook')).toContain('api-logout');
      expect(ids('plaintext')).toContain('api-createToken');
    });
    it('drops scattered title subsequences below the score floor', () => {
      expect(ids('cpk')).not.toContain('new-token'); // c..p..k across "Create API token"
    });
  });

  it('returns no sections when nothing matches', () => {
    expect(searchCommands('zzzz', cmds, [])).toEqual([]);
  });

  it('caps the number of results', () => {
    const many = Array.from({ length: 80 }, (_, i) => ({ id: `c${i}`, title: `Item ${i}`, group: 'X' }));
    expect(searchCommands('item', many, [])[0].items.length).toBe(50);
  });
});

describe('synonyms', () => {
  const cmds = [
    { id: 'admin-auth', title: 'Go to admin sign-in', group: 'Administration', keywords: 'admin sso oidc saml ldap identity providers password login' },
    { id: 'admin-users', title: 'Go to admin users', group: 'Administration', keywords: 'admin accounts people members admins' },
    { id: 'project-members', title: 'Website Relaunch members', group: 'This project', keywords: 'project members people team roles access' },
    { id: 'project-statuses', title: 'Website Relaunch statuses and workflow', group: 'This project', keywords: 'project statuses workflow' },
    { id: 'delete-issue', title: 'Delete issue', group: 'Actions' },
    { id: 'new-issue', title: 'Create issue', group: 'Actions', keywords: 'new add ticket' },
    { id: 'sign-out', title: 'Sign out', group: 'Account', keywords: 'logout log out' },
  ];
  const ids = (q) => (searchCommands(q, cmds, [])[0]?.items ?? []).map((i) => i.command.id);

  it.each(['sso', 'provider', 'sign in', 'sign-in', 'signin', 'log in', 'authentication'])('"%s" offers admin sign-in', (q) => {
    expect(ids(q)).toContain('admin-auth');
    expect(ids(q)).not.toContain('sign-out');
  });
  it('members ranks the current project above admin users', () => {
    expect(ids('members')[0]).toBe('project-members');
    expect(ids('members')).toContain('admin-users');
  });
  it('maps everyday words to the vocabulary', () => {
    expect(ids('remove')).toContain('delete-issue');
    expect(ids('make issue')).toContain('new-issue');
    expect(ids('transitions')).toContain('project-statuses');
    expect(ids('logout')).toEqual(['sign-out']);
  });
  it('ambiguous words do not chain unrelated commands together', () => {
    const more = [
      ...cmds,
      { id: 'go-tokens', title: 'Go to API tokens', group: 'Navigation', keywords: 'pat personal access' },
      { id: 'admin-import', title: 'Import data…', group: 'Administration', keywords: 'import archive jira migrate restore upload project instance' },
    ];
    const found = (q) => (searchCommands(q, more, [])[0]?.items ?? []).map((i) => i.command.id);
    expect(found('members')).not.toContain('go-tokens'); // "personal access" is not about people
    expect(found('remove')).not.toContain('admin-import'); // an export archive is not a deletion
  });
  it('short queries match word starts and runs, not letters scattered mid-word', () => {
    const more = [...cmds, { id: 'help', title: 'Show keyboard shortcuts', group: 'General', keywords: 'help hotkeys keys' }];
    const found = (q) => (searchCommands(q, more, [])[0]?.items ?? []).map((i) => i.command.id);
    expect(found('sso')).toEqual(['admin-auth']); // not S…s…o in "Show keyboard shortcuts"
    expect(found('sk')).toContain('help'); // Show Keyboard: two word starts
    expect(found('sho')).toContain('help'); // a run at a word start
  });
  it('withSynonyms adds a whole group when any of its words appears', () => {
    expect(withSynonyms('Delete issue')).toMatch(/\bremove\b/);
    expect(withSynonyms('Nothing related')).toBe('Nothing related');
  });
});

describe('pushRecent', () => {
  it('moves the id to the front, dedupes and caps', () => {
    expect(pushRecent(['a', 'b', 'c'], 'b')).toEqual(['b', 'a', 'c']);
    expect(pushRecent(['a', 'b', 'c', 'd', 'e'], 'z')).toEqual(['z', 'a', 'b', 'c', 'd']);
  });
});
