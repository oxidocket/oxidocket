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
  it('names settings sections', () => {
    const c = crumbsFor({ route: { name: 'settings' }, params: { tab: 'tokens' } });
    expect(c.map((x) => x.label)).toEqual(['Settings', 'API tokens']);
  });
});
