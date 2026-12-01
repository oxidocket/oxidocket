import { describe, expect, it } from 'vitest';
import { groupMyWork, pickCreateProject, setupSteps } from './home.js';

describe('setup checklist', () => {
  const ids = (steps) => steps.map((s) => s.id);
  it('offers "create a project" only to someone with no projects to work in', () => {
    expect(ids(setupSteps({ hasProjects: false, prefs: {}, tokenCount: 0 }))).toEqual(['project', 'shortcuts', 'theme', 'token']);
    // A member or viewer already has projects: the step is not theirs, not "done".
    expect(ids(setupSteps({ hasProjects: true, prefs: {}, tokenCount: 0 }))).toEqual(['shortcuts', 'theme', 'token']);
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
