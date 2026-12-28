// SPDX-License-Identifier: MPL-2.0

import { describe, expect, it, vi } from 'vitest';
import { looksLikeEndpoint, paletteOrder, quickSections, textQuery } from './quick.js';

const issue = (key, summary) => ({ issue: { id: `id-${key}`, key, summary, status: { name: 'To Do' } }, matched: 'summary', score: 1 });
const results = {
  query: 'login',
  issues: [issue('OXI-4', 'Login fails'), issue('WEB-2', 'Login page')],
  projects: [{ id: 'p1', key: 'LOG', name: 'Logins', is_archived: false, score: 1 }],
};

describe('quick search in the palette', () => {
  const actions = { openIssue: vi.fn(), openProject: vi.fn(), search: vi.fn() };

  it('lists issues, then projects, then a way to search fully', () => {
    const sections = quickSections(results, 'login', { actions });
    expect(sections.map((s) => s.group)).toEqual(['Matching issues', 'Matching projects', 'Search everywhere']);
    const [issues, projects, search] = sections;
    expect(issues.items.map((i) => [i.command.title, i.command.hint])).toEqual([
      ['Login fails', 'OXI-4'],
      ['Login page', 'WEB-2'],
    ]);
    expect(projects.items[0].command.hint).toBe('LOG');
    // Ids never clash with the palette's own commands, and hits are not remembered.
    for (const s of sections) for (const { command } of s.items) expect(command.id.startsWith('quick-')).toBe(true);
    expect(sections.flatMap((s) => s.items).every((i) => i.command.transient)).toBe(true);
    issues.items[0].command.run();
    expect(actions.openIssue).toHaveBeenCalledWith('OXI-4');
    search.items[0].command.run();
    expect(actions.search).toHaveBeenCalledWith('text ~ login');
  });

  it('leaves the exact key to the palette’s own “Open KEY” and skips empty groups', () => {
    const sections = quickSections({ query: 'oxi-4', issues: [issue('OXI-4', 'Login fails')], projects: [] }, 'oxi-4', { actions, jumpKey: 'OXI-4' });
    expect(sections.map((s) => s.group)).toEqual(['Search everywhere']);
  });

  it('offers nothing for stale or empty results', () => {
    expect(quickSections(null, 'x', { actions })).toEqual([]);
    expect(quickSections(results, 'logi', { actions })).toEqual([]);
  });

  it('turns free text into a text search', () => {
    expect(textQuery('login')).toBe('text ~ login');
    expect(textQuery('  login fails ')).toBe('text ~ "login fails"');
  });
});

describe('palette order', () => {
  const actions = { openIssue: vi.fn(), openProject: vi.fn(), search: vi.fn() };
  it('keeps the typed key first and commands before search results, so Enter still runs the best command', () => {
    const sec = (group) => ({ group, items: [{ command: { id: group }, indices: [] }] });
    const order = paletteOrder({ jump: sec('Issue'), commands: [sec('Results')], quick: [sec('Matching issues'), sec('Search everywhere')] });
    expect(order.map((s) => s.group)).toEqual(['Issue', 'Results', 'Matching issues', 'Search everywhere']);
    expect(paletteOrder({ jump: null, commands: [], quick: [] })).toEqual([]);
  });

  it('puts matching issues above API endpoints, and the full search last', () => {
    const sec = (group) => ({ group, items: [{ command: { id: group }, indices: [] }] });
    const order = paletteOrder({ jump: null, commands: [sec('Results')], api: [sec('API endpoints')], quick: [sec('Matching issues'), sec('Matching projects'), sec('Search everywhere')] });
    expect(order.map((s) => s.group)).toEqual(['Results', 'Matching issues', 'Matching projects', 'API endpoints', 'Search everywhere']);
  });

  it('recognises a query for an endpoint', () => {
    for (const q of ['GET /issues', 'post', '/search', ' delete /filters']) expect(looksLikeEndpoint(q), q).toBe(true);
    for (const q of ['login', 'gettext bug', 'OXI-4', '']) expect(looksLikeEndpoint(q), q).toBe(false);
  });

  it('puts pages after issues and projects, and marks what was typed', () => {
    const openPage = vi.fn();
    const page = { id: 'g1', title: 'Log\u202Eins', path: '/x', ancestors: [] };
    const sections = quickSections({ ...results, pages: [{ page, matched: 'title', snippet: null }] }, 'login', { actions: { ...actions, openPage }, place: () => 'Operations' });
    expect(sections.map((s) => s.group)).toEqual(['Matching issues', 'Matching projects', 'Matching pages', 'Search everywhere']);
    const [hit] = sections[2].items;
    expect(hit).toMatchObject({ command: { id: 'quick-page-g1', title: 'Logins', subtitle: 'Operations', icon: 'page', snippet: [] }, indices: [0, 1, 2, 3, 4] });
    hit.command.run();
    expect(openPage).toHaveBeenCalledWith('/x');
    expect(sections[0].items[0].indices).toEqual([0, 1, 2, 3, 4]);
  });

  it('leaves out projects the palette already lists', () => {
    const sections = quickSections(results, 'login', { actions, known: new Set(['p1']) });
    expect(sections.map((s) => s.group)).toEqual(['Matching issues', 'Search everywhere']);
  });
});
