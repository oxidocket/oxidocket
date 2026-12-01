// Breadcrumbs for the top bar and the document title, derived from the route.
import { adminCrumbs } from '../routes/admin/sections.js';

export const SETTINGS_TABS = [
  { id: 'profile', label: 'Profile', icon: 'user' },
  { id: 'appearance', label: 'Appearance', icon: 'sparkle' },
  { id: 'notifications', label: 'Notifications', icon: 'bell' },
  { id: 'security', label: 'Password and sessions', icon: 'shield' },
  { id: 'tokens', label: 'API tokens', icon: 'key' },
];

/** @returns {Array<{ label: string, href?: string, mono?: boolean }>} */
export function crumbsFor(nav, page = {}) {
  const name = nav.route?.name;
  const { key, tab, op } = nav.params ?? {};
  switch (name) {
    case 'project':
      return [{ label: 'Projects', href: '/projects' }, page.title ? { label: page.title } : { label: key ?? '', mono: true }];
    case 'issue': {
      const project = (key ?? '').split('-')[0].toUpperCase();
      return [{ label: 'Projects', href: '/projects' }, { label: page.project || project, href: `/projects/${encodeURIComponent(project)}`, mono: !page.project }, page.title ? { label: page.title } : { label: key ?? '', mono: true }];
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
    case 'settings':
      return [{ label: 'Settings', href: '/settings' }, { label: SETTINGS_TABS.find((t) => t.id === (tab ?? 'profile'))?.label ?? 'Profile' }];
    case 'explorer':
      return op ? [{ label: 'API explorer', href: '/explorer' }, { label: op, mono: true }] : [{ label: 'API explorer' }];
    case 'admin':
      return adminCrumbs(nav.params);
    default:
      return [{ label: nav.route?.title ?? '' }];
  }
}

/** `name` is the instance's name (instance branding). */
export const documentTitle = (crumbs, name = 'OxiDocket') => [...crumbs.map((c) => c.label).reverse(), name].filter(Boolean).join(' – ');
