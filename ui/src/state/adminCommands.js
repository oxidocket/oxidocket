// SPDX-License-Identifier: MPL-2.0

// Palette commands for administrators. Palette-only (no key bindings): the
// global keymap is built before the session loads, so admin-only bindings
// would never apply. Non-administrators get none of these.
import { navigate } from './nav.svelte.js';
import { session } from './session.svelte.js';
import { instance } from './instance.svelte.js';
import { ADMIN_SECTIONS } from '../routes/admin/sections.js';
import { knownApiPaths } from '../lib/openapiDoc.js';

/**
 * @param {Set<string>} [paths] API paths the server offers: `optional` sections
 *   (like Sign-in) appear once their API exists, as in the console's own nav.
 * @returns {import('./commands.js').Command[]}
 */
export function adminCommands(paths = knownApiPaths()) {
  if (!session.user?.is_admin) return [];
  const go = (href) => () => navigate(href);
  return [
    ...ADMIN_SECTIONS.filter((s) => !s.optional || paths.has(s.optional)).map((s) => ({
      id: `admin-${s.id}`,
      title: s.id === 'overview' ? 'Go to administration' : `Go to admin ${s.label.toLowerCase()}`,
      group: 'Administration',
      icon: s.icon,
      keywords: `admin ${s.keywords}`,
      run: go(s.id === 'overview' ? '/admin' : `/admin/${s.id}`),
    })),
    { id: 'admin-new-user', title: 'Create user', group: 'Administration', icon: 'person-plus', keywords: 'admin add new account invite', run: go('/admin/users?new=1') },
    {
      id: 'admin-maintenance',
      title: instance.maintenance?.enabled ? 'Turn off maintenance mode' : 'Turn on maintenance mode',
      group: 'Administration',
      icon: 'wrench',
      keywords: 'toggle maintenance mode pause writes read only admin',
      run: go('/admin/settings?maintenance=toggle'),
    },
    { id: 'admin-banner', title: 'Edit announcement banner', group: 'Administration', icon: 'megaphone', keywords: 'admin banner announce message notice', run: go('/admin/settings#banner') },
    { id: 'admin-import', title: 'Import data…', group: 'Administration', icon: 'download', keywords: 'import archive jira migrate restore upload project instance', run: go('/admin/data#import') },
    { id: 'admin-export-instance', title: 'Export the whole instance', group: 'Administration', icon: 'server', keywords: 'export backup archive download data', run: go('/admin/data#export') },
    { id: 'admin-export-audit', title: 'Export audit log', group: 'Administration', icon: 'download', keywords: 'admin csv ndjson compliance download', run: go('/admin/audit?export=1') },
  ];
}
