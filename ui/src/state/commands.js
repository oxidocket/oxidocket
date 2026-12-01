// The single registry of user actions. The command palette lists them, the
// keymap binds those with `keys`, and the `?` overlay documents them.
import { navigate } from './nav.svelte.js';
import { adminCommands } from './adminCommands.js';
import { ui, toggleSidebar } from './ui.svelte.js';
import { setTheme, theme, THEME_META } from './theme.svelte.js';
import { logout } from './session.svelte.js';
import { projects } from './projects.svelte.js';
import { nextTheme } from '../lib/theme.js';
import { contextCommands } from './registry.svelte.js';
import { issueUi, openCreateIssue } from './issueUi.svelte.js';
import { boardHref, lastBoard, lastBoardAnywhere } from '../boards/links.js';
import { ISSUE_KEYS } from '../lib/issueKeys.js';
import { markAllRead, notifications } from './notifications.svelte.js';

/**
 * @typedef {{ id: string, title: string, group: string, icon?: string, keys?: string, global?: boolean,
 *             keywords?: string, hint?: string, run: () => void, palette?: boolean, bind?: boolean }} Command
 */

const go = (href) => () => navigate(href);

/** The board of the project in view (the last one used there), else the last board used anywhere. */
function goToBoard() {
  const key = issueUi.contextProject;
  const last = lastBoardAnywhere();
  if (key) navigate(boardHref(key, lastBoard(key) ?? undefined));
  else if (last) navigate(boardHref(last.project, last.board));
  else navigate('/projects');
}

/** @returns {Command[]} */
export function baseCommands() {
  return [
    { id: 'palette', title: 'Open command palette', group: 'General', icon: 'command', keys: 'mod+k', global: true, palette: false, run: () => (ui.paletteOpen = !ui.paletteOpen) },
    { id: 'search', title: 'Search', group: 'General', icon: 'search', keys: '/', palette: false, run: () => (ui.paletteOpen = true) },
    { id: 'help', title: 'Show keyboard shortcuts', group: 'General', icon: 'keyboard', keys: '?', keywords: 'help hotkeys keys', run: () => (ui.helpOpen = true) },
    { id: 'sidebar', title: 'Toggle sidebar', group: 'General', icon: 'sidebar', keys: '[', run: toggleSidebar },

    { id: 'go-home', title: 'Go to home', group: 'Navigation', icon: 'home', keys: 'g h', keywords: 'dashboard start', run: go('/') },
    { id: 'go-projects', title: 'Go to projects', group: 'Navigation', icon: 'projects', keys: 'g p', run: go('/projects') },
    { id: 'go-search', title: 'Go to search', group: 'Navigation', icon: 'search', keys: 'g /', keywords: 'oql query find issues advanced', run: go('/search') },
    { id: 'go-filters', title: 'Go to filters', group: 'Navigation', icon: 'filter', keys: 'g f', keywords: 'saved searches starred queries', run: go('/filters') },
    { id: 'go-board', title: 'Go to board', group: 'Navigation', icon: 'board', keys: 'g b', keywords: 'kanban scrum sprint', run: goToBoard },
    { id: 'go-explorer', title: 'Go to API explorer', group: 'Navigation', icon: 'api', keys: 'g a', keywords: 'openapi docs endpoints rest', run: go('/explorer') },
    { id: 'go-notifications', title: 'Notifications', group: 'Navigation', icon: 'bell', keys: 'g n', keywords: 'inbox mentions bell alerts unread', hint: notifications.unread ? `${notifications.unread} unread` : undefined, run: go('/notifications') },
    { id: 'notifications-read', title: 'Mark all notifications read', group: 'Actions', icon: 'check', keywords: 'mark all read clear inbox notifications', run: () => markAllRead() },
    { id: 'go-settings', title: 'Go to settings', group: 'Navigation', icon: 'settings', keys: 'g s', keywords: 'profile account preferences', run: go('/settings') },
    { id: 'go-tokens', title: 'Go to API tokens', group: 'Navigation', icon: 'key', keys: 'g t', keywords: 'pat personal access', run: go('/settings/tokens') },
    { id: 'go-security', title: 'Go to password and sessions', group: 'Navigation', icon: 'shield', keywords: 'security sign out devices', run: go('/settings/security') },

    { id: 'new-issue', title: 'Create issue', group: 'Actions', icon: 'plus', keys: ISSUE_KEYS.create, keywords: 'new add ticket bug task story', run: () => openCreateIssue() },
    {
      id: 'new-project',
      title: 'Create project',
      group: 'Actions',
      icon: 'plus',
      keys: 'n p',
      keywords: 'new add',
      run: () => {
        navigate('/projects');
        ui.createProjectPending = true;
      },
    },
    { id: 'new-token', title: 'Create API token', group: 'Actions', icon: 'key', keywords: 'new pat personal access', run: go('/settings/tokens?new=1') },
    {
      id: 'theme-cycle',
      title: 'Cycle theme',
      group: 'Theme',
      icon: 'sparkle',
      keys: 'shift+t',
      keywords: 'dark light appearance',
      run: () => setTheme(nextTheme(theme.pref)),
    },
    ...Object.entries(THEME_META).map(([pref, m]) => ({
      id: `theme-${pref}`,
      title: `Use ${m.label.toLowerCase()} theme`,
      group: 'Theme',
      icon: m.icon,
      keywords: 'appearance colour color mode',
      hint: theme.pref === pref ? 'Current' : undefined,
      run: () => setTheme(pref),
    })),
    { id: 'sign-out', title: 'Sign out', group: 'Account', icon: 'log-out', keywords: 'logout log out', run: () => logout().then(() => navigate('/login')) },
    ...adminCommands(),
  ];
}

/** Base commands plus those the current screens registered (registry.svelte.js). */
export const allCommands = () => [...baseCommands(), ...contextCommands()];

/** Commands the global keymap binds. */
export const boundCommands = () => allCommands().filter((c) => c.keys && c.bind !== false);

/** A palette entry that opens a project (archived ones too, so they can be found and restored). */
export const projectCommand = (p) => ({
  id: `project-${p.id}`,
  title: p.name,
  group: 'Projects',
  icon: 'projects',
  hint: p.is_archived ? `${p.key} · archived` : p.key,
  keywords: p.is_archived ? `${p.key} archived` : p.key,
  run: go(`/projects/${encodeURIComponent(p.key)}`),
});

/** Commands for the palette: base and context actions plus one entry per project. */
export function paletteCommands(extra = []) {
  return [...allCommands().filter((c) => c.palette !== false), ...projects.items.map(projectCommand), ...extra];
}
