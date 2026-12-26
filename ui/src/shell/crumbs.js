// SPDX-License-Identifier: MPL-2.0

// Breadcrumbs for the top bar and the document title, derived from the route.
import { basePath } from '../lib/pages/paths.js';
import { adminCrumbs } from '../routes/admin/sections.js';

export const SETTINGS_TABS = [
  { id: 'profile', label: 'Profile', icon: 'user' },
  { id: 'appearance', label: 'Appearance', icon: 'sparkle' },
  { id: 'notifications', label: 'Notifications', icon: 'bell' },
  { id: 'security', label: 'Password and sessions', icon: 'shield' },
  { id: 'tokens', label: 'API tokens', icon: 'key' },
  { id: 'files', label: 'Files', icon: 'paperclip' },
];

/** `lead`: a prefix of the label that must stay whole (an issue key) when it is truncated;
 * `short`: what to show instead of the label when space is tight (a project key).
 * @returns {Array<{ label: string, href?: string, mono?: boolean, lead?: string, short?: string }>} */
export function crumbsFor(nav, page = {}) {
  // A page that found nothing (a missing project, issue or board) says so.
  if (page.missing) return [{ label: 'Not found' }];
  const name = nav.route?.name;
  const { key, tab, op } = nav.params ?? {};
  switch (name) {
    case 'project':
      return [{ label: 'Projects', href: '/projects' }, page.title ? { label: page.title } : { label: key ?? '', mono: true }];
    case 'issue': {
      const project = (key ?? '').split('-')[0].toUpperCase();
      // The title is "KEY summary": `lead` marks the key, which is never truncated.
      const lead = page.title?.split(' ')[0];
      const last = page.title ? { label: page.title, ...(lead && lead.toUpperCase() === (key ?? '').toUpperCase() ? { lead } : {}) } : { label: key ?? '', mono: true };
      return [{ label: 'Projects', href: '/projects' }, { label: page.project || project, href: `/projects/${encodeURIComponent(project)}`, mono: !page.project, short: project }, last];
    }
    case 'projectSettings':
      return [{ label: 'Projects', href: '/projects' }, { label: page.title || key, href: `/projects/${encodeURIComponent(key ?? '')}`, mono: !page.title }, { label: 'Settings' }];
    case 'board': {
      const project = { label: page.project || key, href: `/projects/${encodeURIComponent(key ?? '')}`, mono: !page.project };
      const head = [{ label: 'Projects', href: '/projects' }, project];
      const board = nav.params.board;
      if (!board) return [...head, { label: 'Boards' }];
      const tabLabel = { backlog: 'Backlog', reports: 'Reports', settings: 'Settings' }[tab ?? ''];
      const name = page.title || 'Board';
      return tabLabel ? [...head, { label: name, href: `/projects/${encodeURIComponent(key ?? '')}/boards/${board}` }, { label: tabLabel }] : [...head, { label: name }];
    }
    case 'page': {
      const space = page.space || nav.params.space;
      const project = page.projectKey || key;
      // A permanent link does not say which project it leads to.
      if (!project && !space) return [{ label: page.title || 'Page' }];
      const href = `/projects/${encodeURIComponent(project)}`;
      // A space is nothing but its pages, so they need no name of their own.
      const pages = space ? { label: page.project || space, href: basePath({ space }) } : { label: 'Pages', href: `${href}/pages` };
      const head = space ? [{ label: 'Spaces', href: '/u' }] : [{ label: 'Projects', href: '/projects' }, { label: page.project || project, href, mono: !page.project, short: project }];
      // Someone who may not edit reads the page, whatever the address says.
      const view = page.view ?? nav.query?.view;
      if (!nav.params.path && !nav.params.id) {
        const screen = { new: 'New page', trash: 'Trash', settings: 'Settings' }[view];
        return screen ? [...head, pages, { label: screen }] : [...head, { label: pages.label }];
      }
      const title = page.title || 'Page';
      const screen = { edit: 'Edit', history: 'History' }[view];
      // Its place among the pages stands above its title, on the page itself.
      return [...head, ...(space ? [pages] : []), ...(screen ? [{ label: title, href: nav.path }, { label: screen }] : [{ label: title }])];
    }
    case 'settings':
      return [{ label: 'Settings', href: '/settings' }, { label: SETTINGS_TABS.find((t) => t.id === (tab ?? 'profile'))?.label ?? 'Not found' }];
    case 'explorer':
      return op ? [{ label: 'API explorer', href: '/explorer' }, page.title ? { label: page.title } : { label: op, mono: true }] : [{ label: 'API explorer' }];
    case 'admin':
      return adminCrumbs(nav.params);
    default:
      return [{ label: nav.route?.title ?? '' }];
  }
}

// Routes whose title names something the page loads (a project, issue, board
// or API operation): until the page reports it, the title would show a key.
const NAMED_BY_PAGE = { project: () => true, issue: () => true, projectSettings: () => true, board: (p) => !!p.board, page: (p) => !!(p.path || p.id), explorer: (p) => !!p.op };

/**
 * Is the tab title final? It needs the instance name (`GET /instance` done)
 * and, on named pages, the page's own title. Writing earlier makes the tab
 * flip from "OxiDocket" to the instance name and from "WR" to the project name.
 */
export function titleSettled(nav, page = {}, instanceStatus = 'ready') {
  if (instanceStatus === 'idle' || instanceStatus === 'loading') return false;
  const named = NAMED_BY_PAGE[nav.route?.name];
  // The outline of a personal space is called what the space is.
  if (nav.route?.name === 'page' && nav.params?.space && !nav.params.path) return !!page.project || !!page.missing;
  return !named?.(nav.params ?? {}) || !!page.title || !!page.missing;
}

/**
 * What to do with the tab title now: `write` it (final), `wait` (the instance
 * name is unknown, so any title would flip later; no fallback either), or
 * `fallback` (only the page's own name is missing: write the interim title if
 * it never arrives, e.g. the load failed). Missing things are final: "Not found".
 */
export function titlePlan(nav, page = {}, instanceStatus = 'ready') {
  if (instanceStatus === 'idle' || instanceStatus === 'loading') return 'wait';
  return titleSettled(nav, page, instanceStatus) ? 'write' : 'fallback';
}

/** `name` is the instance's name (instance branding). */
export const documentTitle = (crumbs, name = 'OxiDocket') => [...crumbs.map((c) => c.label).reverse(), name].filter(Boolean).join(' – ');
