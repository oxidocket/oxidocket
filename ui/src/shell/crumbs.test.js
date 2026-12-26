// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it } from 'vitest';
import { crumbsFor, documentTitle, titlePlan, titleSettled } from './crumbs.js';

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
  it('places pages under their project', () => {
    const at = (params, page = {}, view) => crumbsFor({ route: { name: 'page' }, path: '/here', params, query: { view } }, page);
    const named = { title: 'Install', project: 'OxiDocket', projectKey: 'OXI' };
    expect(at({ key: 'OXI' }).map((c) => c.label)).toEqual(['Projects', 'OXI', 'Pages']);
    expect(at({ key: 'OXI' }, {}, 'trash').map((c) => c.label)).toEqual(['Projects', 'OXI', 'Pages', 'Trash']);
    expect(at({ key: 'OXI', path: 'install-abcdefg2' }, named).map((c) => c.label)).toEqual(['Projects', 'OxiDocket', 'Install']);
    expect(at({ key: 'OXI', path: 'install-abcdefg2' }, named, 'history').slice(2)).toEqual([{ label: 'Install', href: '/here' }, { label: 'History' }]);
    // A permanent link names no project until the page is there.
    expect(at({ id: 'abcdefg2' }).map((c) => c.label)).toEqual(['Page']);
    expect(at({ id: 'abcdefg2' }, named)[1]).toMatchObject({ label: 'OxiDocket', href: '/projects/OXI' });
    expect(titleSettled({ route: { name: 'page' }, params: { id: 'abcdefg2' } }, {})).toBe(false);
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

describe('unknown settings tabs', () => {
  it('are titled as not found, not as the default tab', () => {
    const c = crumbsFor({ route: { name: 'settings' }, params: { tab: 'data' } });
    expect(documentTitle(c)).toBe('Not found – Settings – OxiDocket');
  });
});

describe('missing things', () => {
  it.each([
    ['project', { key: 'NOPE' }],
    ['projectSettings', { key: 'NOPE' }],
    ['board', { key: 'NOPE', board: 'b1' }],
    ['issue', { key: 'NOPE-1' }],
  ])('a missing %s is titled "Not found", and that is final', (name, params) => {
    const nav = { route: { name }, params };
    expect(documentTitle(crumbsFor(nav, { missing: true }), 'Acme Tracker')).toBe('Not found – Acme Tracker');
    expect(titlePlan(nav, { missing: true }, 'ready')).toBe('write');
  });
});

describe('titlePlan', () => {
  const settings = { route: { name: 'projectSettings' }, params: { key: 'WR' } };
  it('never writes before the instance name is known, not even as a fallback', () => {
    expect(titlePlan(settings, {}, 'loading')).toBe('wait');
    expect(titlePlan(settings, {}, 'idle')).toBe('wait');
  });
  it('waits a while for a named page, then falls back to the interim title', () => {
    expect(titlePlan(settings, {}, 'ready')).toBe('fallback');
    expect(titlePlan(settings, { title: 'Website Relaunch' }, 'ready')).toBe('write');
    expect(titlePlan({ route: { name: 'home' }, params: {} }, {}, 'error')).toBe('write');
  });
});

describe('titleSettled', () => {
  const settings = { route: { name: 'projectSettings' }, params: { key: 'WR' } };
  const home = { route: { name: 'home' }, params: {} };
  const op = { route: { name: 'explorer' }, params: { op: 'getUser' } };

  it('waits for the instance name before writing any title', () => {
    expect(titleSettled(home, {}, 'loading')).toBe(false);
    expect(titleSettled(home, {}, 'idle')).toBe(false);
    expect(titleSettled(home, {}, 'ready')).toBe(true);
    expect(titleSettled(home, {}, 'error')).toBe(true); // the defaults are final
  });

  it('waits for project-scoped pages to report their name', () => {
    expect(titleSettled(settings, {}, 'ready')).toBe(false); // would flash "Settings – WR"
    expect(titleSettled(settings, { title: 'Website Relaunch' }, 'ready')).toBe(true);
    expect(titleSettled({ route: { name: 'issue' }, params: { key: 'WR-1' } }, { title: 'WR-1 Fix' }, 'ready')).toBe(true);
    expect(titleSettled({ route: { name: 'board' }, params: { key: 'WR' } }, {}, 'ready')).toBe(true); // board list
    expect(titleSettled({ route: { name: 'board' }, params: { key: 'WR', board: 'b1' } }, {}, 'ready')).toBe(false);
  });

  it('titles explorer operations by their summary', () => {
    expect(titleSettled(op, {}, 'ready')).toBe(false);
    expect(documentTitle(crumbsFor(op, { title: 'Get a user by id or username' }))).toBe('Get a user by id or username – API explorer – OxiDocket');
  });
});
