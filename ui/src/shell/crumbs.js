// Breadcrumbs for the top bar and the document title, derived from the route.

export const SETTINGS_TABS = [
  { id: 'profile', label: 'Profile', icon: 'user' },
  { id: 'appearance', label: 'Appearance', icon: 'sparkle' },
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
    case 'settings':
      return [{ label: 'Settings', href: '/settings' }, { label: SETTINGS_TABS.find((t) => t.id === (tab ?? 'profile'))?.label ?? 'Profile' }];
    case 'explorer':
      return op ? [{ label: 'API explorer', href: '/explorer' }, { label: op, mono: true }] : [{ label: 'API explorer' }];
    default:
      return [{ label: nav.route?.title ?? '' }];
  }
}

export const documentTitle = (crumbs) => [...crumbs.map((c) => c.label).reverse(), 'OxiDocket'].filter(Boolean).join(' – ');
