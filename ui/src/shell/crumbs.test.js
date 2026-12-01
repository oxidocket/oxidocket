import { describe, expect, it } from 'vitest';
import { crumbsFor, documentTitle } from './crumbs.js';

const project = { route: { name: 'project', title: 'Project' }, params: { key: 'OXI' } };

describe('crumbsFor / documentTitle', () => {
  it('shows the key until the project name is known', () => {
    expect(crumbsFor(project).at(-1)).toEqual({ label: 'OXI', mono: true });
    expect(documentTitle(crumbsFor(project))).toBe('OXI – Projects – OxiDocket');
  });
  it('uses the project name for the crumb and tab title once loaded', () => {
    expect(documentTitle(crumbsFor(project, { title: 'OxiDocket' }))).toBe('OxiDocket – Projects – OxiDocket');
  });
  it('places issues under their project', () => {
    const issue = { route: { name: 'issue' }, params: { key: 'oxi-42' } };
    expect(crumbsFor(issue).map((c) => c.label)).toEqual(['Projects', 'OXI', 'oxi-42']);
    expect(crumbsFor(issue)[1].href).toBe('/projects/OXI');
    expect(documentTitle(crumbsFor(issue, { title: 'OXI-42 Fix login' }))).toBe('OXI-42 Fix login – OXI – Projects – OxiDocket');
    // Like the project and settings crumbs, the project shows by name once known.
    expect(crumbsFor(issue, { title: 'OXI-42 Fix login', project: 'OxiDocket' })[1]).toEqual({ label: 'OxiDocket', href: '/projects/OXI', mono: false, short: 'OXI' });
    // The key leads the last crumb and is never cut; only the summary gives way.
    expect(crumbsFor(issue, { title: 'OXI-42 Fix login' })[2]).toEqual({ label: 'OXI-42 Fix login', lead: 'OXI-42' });
  });
  it('names project settings', () => {
    const c = crumbsFor({ route: { name: 'projectSettings' }, params: { key: 'OXI' } }, { title: 'OxiDocket' });
    expect(c.map((x) => x.label)).toEqual(['Projects', 'OxiDocket', 'Settings']);
  });
  it('names boards and their tabs', () => {
    const at = (params, page) => crumbsFor({ route: { name: 'board' }, params: { key: 'OXI', ...params } }, page);
    expect(at({ board: 'b1' }, { title: 'Team board', project: 'OxiDocket' })).toEqual([
      { label: 'Projects', href: '/projects' },
      { label: 'OxiDocket', href: '/projects/OXI', mono: false },
      { label: 'Team board' },
    ]);
    expect(at({ board: 'b1', tab: 'reports' }, { title: 'Team board', project: 'OxiDocket' }).map((c) => c.label)).toEqual(['Projects', 'OxiDocket', 'Team board', 'Reports']);
    expect(at({ board: 'b1', tab: 'reports' }, { title: 'Team board' })[2]).toEqual({ label: 'Team board', href: '/projects/OXI/boards/b1' });
    expect(at({}, {}).map((c) => c.label)).toEqual(['Projects', 'OXI', 'Boards']);
  });
  it('names settings sections', () => {
    const c = crumbsFor({ route: { name: 'settings' }, params: { tab: 'tokens' } });
    expect(c.map((x) => x.label)).toEqual(['Settings', 'API tokens']);
  });
});
