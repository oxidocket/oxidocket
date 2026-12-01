// Breadcrumbs for the top bar and the document title, derived from the route.
import { adminCrumbs } from '../routes/admin/sections.js';

export const SETTINGS_TABS = [
  { id: 'profile', label: 'Profile', icon: 'user' },
  { id: 'appearance', label: 'Appearance', icon: 'sparkle' },
  { id: 'notifications', label: 'Notifications', icon: 'bell' },
  { id: 'security', label: 'Password and sessions', icon: 'shield' },
  { id: 'tokens', label: 'API tokens', icon: 'key' },
];

/** `lead`: a prefix of the label that must stay whole (an issue key) when it is truncated;
 * `short`: what to show instead of the label when space is tight (a project key).
 * @returns {Array<{ label: string, href?: string, mono?: boolean, lead?: string, short?: string }>} */
export function crumbsFor(nav, page = {}) {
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
