// SPDX-License-Identifier: MPL-2.0

// The admin console's sections: sub-navigation, breadcrumbs and palette
// commands all read this list. `optional` sections appear only when the
// server offers their API (feature-detected from the OpenAPI document).

export const ADMIN_SECTIONS = [
  { id: 'overview', label: 'Overview', icon: 'pulse', keywords: 'doctor health system version uptime' },
  { id: 'settings', label: 'Settings', icon: 'settings', keywords: 'instance name logo banner signup maintenance theme' },
  { id: 'users', label: 'Users', icon: 'people', keywords: 'accounts people members admins' },
  { id: 'spaces', label: 'Spaces', icon: 'lock', keywords: 'personal spaces pages private open access give away owner' },
  { id: 'audit', label: 'Audit log', icon: 'history', keywords: 'events history compliance export' },
  { id: 'jobs', label: 'Jobs', icon: 'queue', keywords: 'background queue workers retry' },
  { id: 'sessions', label: 'Sessions', icon: 'laptop', keywords: 'signed on signed in devices revoke' },
  { id: 'data', label: 'Import & export', icon: 'download', keywords: 'import export backup restore archive jira migrate data portability' },
  { id: 'auth', label: 'Sign-on', icon: 'chain', keywords: 'sign on sign-on sign in sso single sign-on oidc saml ldap identity provider providers password login authentication', optional: '/api/v1/admin/auth-providers' },
];

/** @returns {typeof ADMIN_SECTIONS[number] | undefined} */
export const adminSection = (id) => ADMIN_SECTIONS.find((s) => s.id === (id ?? 'overview'));

/** Breadcrumbs for /admin/:section?/:id? */
export function adminCrumbs(params = {}) {
  const s = adminSection(params.section);
  if (!s || s.id === 'overview') return [{ label: 'Administration' }];
  return [{ label: 'Administration', href: '/admin' }, { label: s.label }];
}
