// SPDX-License-Identifier: MPL-2.0

// @vitest-environment jsdom
// Palette commands that depend on who you are and where you are.
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { baseCommands, paletteCommands } from './commands.js';
import { adminCommands } from './adminCommands.js';
import { session } from './session.svelte.js';
import { projects } from './projects.svelte.js';
import { issueUi, createIssueRefusal, rememberProject } from './issueUi.svelte.js';
import { lastBoardAnywhere, rememberBoard } from '../boards/links.js';
import { forgetPerson } from '../lib/forget.js';
import { navigate } from './nav.svelte.js';
import { searchCommands } from '../lib/palette.js';
import { registerCommands } from './registry.svelte.js';
import { adoptSpace, resetSpaces } from './spaces.svelte.js';

const project = (key, name, my_role, extra = {}) => ({ id: key, key, name, my_role, is_archived: false, ...extra });
const ids = (cmds) => cmds.map((c) => c.id);
const AUTH = '/api/v1/admin/auth-providers';

beforeEach(() => {
  session.user = { id: 'u1', username: 'ada', is_admin: false };
  projects.items = [];
  projects.status = 'ready';
  issueUi.contextProject = '';
});
afterEach(() => {
  session.user = null;
  projects.items = [];
  projects.status = 'idle';
});

describe('admin sign-in in the palette', () => {
  it('appears for administrators once the server offers the API', () => {
    session.user.is_admin = true;
    expect(ids(adminCommands(new Set()))).not.toContain('admin-auth');
    expect(ids(adminCommands(new Set([AUTH])))).toContain('admin-auth');
  });
  it('is found by sso, provider and sign in', () => {
    session.user.is_admin = true;
    const cmds = adminCommands(new Set([AUTH]));
    for (const q of ['sso', 'provider', 'sign in', 'sign-in']) {
      expect(ids(searchCommands(q, cmds, [])[0].items.map((i) => i.command))).toContain('admin-auth');
    }
  });
  it('never appears for non-administrators', () => {
    expect(adminCommands(new Set([AUTH]))).toEqual([]);
  });
});

describe('current project targets', () => {
  it('offers settings, then each settings tab: workflow, statuses, members, issue types', () => {
    projects.items = [project('WR', 'Website Relaunch', 'admin')];
    issueUi.contextProject = 'WR';
    const cmds = paletteCommands();
    const byId = Object.fromEntries(cmds.map((c) => [c.id, c]));
    expect(byId['project-settings']?.title).toBe('Website Relaunch settings');
    expect(byId['project-workflow']).toMatchObject({ title: 'Project settings: Workflow', hint: 'Website Relaunch' });
    expect(byId['project-statuses']?.title).toBe('Project settings: Statuses');
    expect(byId['project-members']?.title).toBe('Project settings: Members');
    expect(byId['project-types']?.title).toBe('Project settings: Issue types');
  });
  it.each([
    ['workflow', 'project-workflow'],
    ['statuses', 'project-statuses'],
    ['status', 'project-statuses'],
    ['transitions', 'project-workflow'],
    ['issue types', 'project-types'],
  ])('"%s" offers the project settings tab before the admin console', (q, id) => {
    session.user.is_admin = true;
    projects.items = [project('WR', 'Website Relaunch', 'admin')];
    issueUi.contextProject = 'WR';
    const cmds = [...paletteCommands(adminCommands(new Set([AUTH])))];
    expect(searchCommands(q, cmds, [])[0].items[0].command.id).toBe(id);
  });
  it('the admin console is not offered for workflow words at all', () => {
    session.user.is_admin = true;
    for (const q of ['workflow', 'statuses']) {
      const found = searchCommands(q, adminCommands(new Set([AUTH])), []);
      expect(found.flatMap((g) => g.items.map((i) => i.command.id))).toEqual([]);
    }
  });
  it('"members" offers the project members before anything else', () => {
    session.user.is_admin = true;
    projects.items = [project('WR', 'Website Relaunch', 'admin')];
    issueUi.contextProject = 'WR';
    const top = searchCommands('members', paletteCommands(), [])[0].items[0].command;
    expect(top.id).toBe('project-members');
  });
  it('never lists two commands with the same id (a screen\'s own command wins)', () => {
    projects.items = [project('WR', 'Website Relaunch', 'admin')];
    issueUi.contextProject = 'WR';
    const stop = registerCommands([{ id: 'project-settings', title: 'Open project settings', group: 'Navigation', run: () => {} }]);
    const cmds = paletteCommands();
    stop();
    expect(new Set(ids(cmds)).size).toBe(cmds.length);
    expect(cmds.find((c) => c.id === 'project-settings').title).toBe('Open project settings');
    // It is found by the same words as the generic one.
    expect(cmds.find((c) => c.id === 'project-settings').keywords).toContain('issues tickets pages');
  });
  it('only to project admins and instance admins, where they do not dead-end', () => {
    const targets = () => ids(paletteCommands()).filter((id) => ['project-settings', 'project-workflow', 'project-members', 'project-statuses', 'project-types'].includes(id));
    issueUi.contextProject = 'WR';
    for (const role of ['viewer', 'member']) {
      projects.items = [project('WR', 'Website Relaunch', role)];
      expect(targets()).toEqual([]);
    }
    session.user.is_admin = true;
    expect(targets()).toHaveLength(5);
  });
  it('the switches for issues and pages are found by either word', () => {
    projects.items = [project('OXI', 'OxiDocket', 'admin')];
    issueUi.contextProject = 'OXI';
    const { keywords } = paletteCommands().find((c) => c.id === 'project-settings');
    for (const word of ['issues', 'tickets', 'pages']) expect(keywords.split(' ')).toContain(word);
  });
  it('nothing about tickets where they are off, and `c` says why', () => {
    projects.items = [project('WIKI', 'Handbook', 'admin', { tickets_enabled: false }), project('OXI', 'OxiDocket', 'admin')];
    issueUi.contextProject = 'WIKI';
    const offered = ids(paletteCommands());
    for (const id of ['project-workflow', 'project-statuses', 'project-types', 'go-board', 'new-issue']) expect(offered).not.toContain(id);
    expect(offered).toContain('project-members');
    expect(createIssueRefusal('WIKI')).toBe('Issues are off in Handbook.');
    expect(createIssueRefusal('OXI')).toBeNull();
    issueUi.contextProject = 'OXI';
    expect(ids(paletteCommands())).toContain('go-board');
  });
  it('"oxi" finds the project itself first', () => {
    projects.items = [project('OXI', 'OxiDocket', 'admin')];
    issueUi.contextProject = 'OXI';
    expect(searchCommands('oxi', paletteCommands(), [])[0].items[0].command.id).toBe('project-OXI');
  });
  it('offers nothing without a project in view', () => {
    expect(ids(paletteCommands()).filter((id) => id.startsWith('project-') && !/^project-[A-Z]/.test(id))).toEqual([]);
  });
});

describe('create issue', () => {
  it('one refusal message, whichever path asks', () => {
    projects.items = [project('WR', 'Website Relaunch', 'viewer')];
    expect(createIssueRefusal('WR')).toBe("You can't create issues in Website Relaunch: you can only view it.");
    expect(createIssueRefusal('')).toBe("You can't create issues yet: you aren't a member of any project.");
    projects.items.push(project('OXI', 'OxiDocket', 'member'));
    expect(createIssueRefusal('')).toBeNull();
    expect(createIssueRefusal('OXI')).toBeNull();
  });
  it('is hidden from the palette when it would be refused, but its key stays bound', () => {
    projects.items = [project('WR', 'Website Relaunch', 'viewer')];
    issueUi.contextProject = 'WR';
    expect(ids(paletteCommands())).not.toContain('new-issue');
    expect(ids(baseCommands())).toContain('new-issue'); // `c` explains why
    issueUi.contextProject = '';
    projects.items.push(project('OXI', 'OxiDocket', 'member'));
    expect(ids(paletteCommands())).toContain('new-issue');
  });
});

describe('personal projects in the palette', () => {
  const space = (id, name, owner) => ({ id, name, owner: { id: owner, username: name, display_name: '' }, visibility: 'private', my_role: 'admin', shared_with_me: owner !== 'u1', read_only: null, access_expires_at: null });
  const titled = (id) => paletteCommands().find((c) => c.id === id)?.title;
  afterEach(() => resetSpaces());
  it('offer to create yours, then to go there', () => {
    expect(titled('go-space')).toBe('Create my personal project');
    adoptSpace(space('s1', 'ada', 'u1'));
    expect(titled('go-space')).toBe('Go to my personal project');
  });
  it('include those shared with you', () => {
    adoptSpace(space('s2', 'grace', 'u2'));
    expect(paletteCommands().find((c) => c.id === 'space-s2')).toMatchObject({ title: 'grace', group: 'Projects', hint: 'Personal · grace' });
  });
});

describe('going where you were last', () => {
  const press = (keys) => baseCommands().find((c) => c.keys === keys).run();
  beforeEach(() => {
    projects.items = [project('ONE', 'One', 'member')];
    rememberBoard('ONE', 'b1');
    rememberProject('ONE');
  });

  it('opens the last board, or the pages of the last project', () => {
    press('g b');
    expect(location.pathname).toBe('/projects/ONE/boards/b1');
    press('g d');
    expect(location.pathname).toBe('/projects/ONE/pages');
  });

  it('never leads into a project you cannot see', () => {
    projects.items = [project('TWO', 'Two', 'member')];
    for (const keys of ['g b', 'g d']) {
      press(keys);
      expect(location.pathname, keys).toBe('/projects');
      navigate('/');
    }
  });

  it('is forgotten when you sign out', () => {
    forgetPerson();
    expect([lastBoardAnywhere(), issueUi.lastProject]).toEqual([null, '']);
    expect(Object.keys(localStorage).filter((k) => /last/i.test(k))).toEqual([]);
  });
});
