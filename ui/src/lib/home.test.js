// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { groupMyWork, myWorkGroups, pickCreateProject, setupSteps } from './home.js';

describe('setup checklist', () => {
  const ids = (steps) => steps.map((s) => s.id);
  it('offers "create a project" only to someone with no projects to work in', () => {
    expect(ids(setupSteps({ hasProjects: false, prefs: {}, tokenCount: 0 }))).toEqual(['project', 'shortcuts', 'theme', 'token']);
    // A member or viewer already has projects: the step is not theirs, not "done".
    expect(ids(setupSteps({ hasProjects: true, prefs: {}, tokenCount: 0 }))).toEqual(['shortcuts', 'theme', 'token']);
  });
  it('offers instance admins the steps to set up the instance', () => {
    const admin = { userCount: 1, providerCount: 0, branded: false };
    expect(ids(setupSteps({ hasProjects: true, prefs: {}, tokenCount: 0, admin }))).toEqual(['invite', 'signin', 'branding', 'shortcuts', 'theme', 'token']);
    const done = setupSteps({ hasProjects: true, prefs: {}, tokenCount: 0, admin: { userCount: 3, providerCount: 1, branded: true } });
    expect(done.filter((s) => ['invite', 'signin', 'branding'].includes(s.id)).every((s) => s.done)).toBe(true);
    // Unknown (still loading, or not allowed): offered, not done.
    expect(setupSteps({ hasProjects: true, prefs: {}, tokenCount: 0, admin: { userCount: null, providerCount: null, branded: false } }).find((s) => s.id === 'signin').done).toBe(false);
  });

  it('counts a theme chosen anywhere (the preference differs from the default), not only through Home', () => {
    const theme = (prefs) => setupSteps({ hasProjects: true, prefs, tokenCount: 0, defaultTheme: 'dark' }).find((s) => s.id === 'theme').done;
    expect(theme({ theme: 'light' })).toBe(true);
    expect(theme({ theme: 'dark' })).toBe(false);
    expect(theme({ theme: 'dark', picked_theme: true })).toBe(true);
  });

  it('marks what you did yourself', () => {
    const steps = setupSteps({ hasProjects: true, prefs: { seen_shortcuts: true, picked_theme: true }, tokenCount: 2 });
    expect(steps.every((s) => s.done)).toBe(true);
    expect(setupSteps({ hasProjects: true, prefs: {}, tokenCount: null }).find((s) => s.id === 'token').done).toBe(false);
  });
});

describe('my work', () => {
  const st = (id, name, category) => ({ id, name, category });
  const issue = (key, status) => ({ id: key, key, status });
  const doing = st('s2', 'In Progress', 'in_progress');
  const review = st('s3', 'In Review', 'in_progress');
  const todo = st('s1', 'To Do', 'todo');
  it('groups open issues by status, work in progress first, keeping the order within each', () => {
    const groups = groupMyWork([issue('A-1', todo), issue('A-2', doing), issue('B-1', review), issue('A-3', doing), issue('C-1', st('x', 'to do', 'todo'))]);
    expect(groups.map((g) => [g.name, g.issues.map((i) => i.key)])).toEqual([
      ['In Progress', ['A-2', 'A-3']],
      ['In Review', ['B-1']],
      ['To Do', ['A-1', 'C-1']],
    ]);
    expect(groups[0]).toMatchObject({ category: 'in_progress', count: 2 });
  });
  it('merges same-named statuses of different projects and ignores done ones', () => {
    expect(groupMyWork([issue('A-1', st('d', 'Done', 'done'))])).toEqual([]);
    expect(groupMyWork([]).length).toBe(0);
  });
});

describe('my work from status facets', () => {
  const issue = (key, name, category = 'in_progress') => ({ id: key, key, status: { name, category } });
  it('shows every status with its exact count, with the issues loaded for it', () => {
    const facets = [
      { name: 'In Progress', category: 'in_progress', color: '#1', count: 120 },
      { name: 'To Do', category: 'todo', color: '#2', count: 5 },
    ];
    const groups = myWorkGroups(facets, [issue('A-1', 'In Progress'), issue('A-2', 'in progress')]);
    expect(groups.map((g) => [g.name, g.count, g.issues.map((i) => i.key)])).toEqual([
      ['In Progress', 120, ['A-1', 'A-2']],
      ['To Do', 5, []],
    ]);
  });
  it('puts work in progress first, then by count, and leaves out done', () => {
    const groups = myWorkGroups([
      { name: 'To Do', category: 'todo', count: 50 },
      { name: 'Done', category: 'done', count: 9 },
      { name: 'Review', category: 'in_progress', count: 2 },
    ], []);
    expect(groups.map((g) => g.name)).toEqual(['Review', 'To Do']);
  });
});

describe('create issue: which project', () => {
  const creatable = [{ key: 'API' }, { key: 'OXI' }, { key: 'WEB' }];
  it('uses the project asked for, then the one on screen, then the last used', () => {
    expect(pickCreateProject({ requested: 'WEB', context: 'OXI', last: 'API', creatable })).toBe('WEB');
    expect(pickCreateProject({ context: 'OXI', last: 'API', creatable })).toBe('OXI');
    expect(pickCreateProject({ context: '', last: 'WEB', creatable })).toBe('WEB');
  });
  it('skips projects you cannot create in, and falls back to the first', () => {
    expect(pickCreateProject({ context: 'RO', last: 'GONE', creatable })).toBe('API');
    expect(pickCreateProject({ last: 'OXI', recent: 'WEB', creatable })).toBe('OXI');
    expect(pickCreateProject({ recent: 'WEB', creatable })).toBe('WEB');
    expect(pickCreateProject({ creatable: [] })).toBe('');
  });
});
