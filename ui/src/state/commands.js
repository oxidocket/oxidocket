// SPDX-License-Identifier: MPL-2.0

// The single registry of user actions. The command palette lists them, the
// keymap binds those with `keys`, and the `?` overlay documents them.
import { navigate } from './nav.svelte.js';
import { adminCommands } from './adminCommands.js';
import { ui, toggleSidebar } from './ui.svelte.js';
import { setTheme, theme, THEME_META } from './theme.svelte.js';
import { session } from './session.svelte.js';
import { signOut } from './signOut.js';
import { projects } from './projects.svelte.js';
import { nextTheme } from '../lib/theme.js';
import { unreadText } from '../lib/notificationText.js';
import { hasPages, hasTickets } from '../lib/projects.js';
import { contextCommands } from './registry.svelte.js';
import { issueUi, openCreateIssue, createIssueRefusal } from './issueUi.svelte.js';
import { createPageHere, newPageRefusal, pageUi } from '../pages/actions.svelte.js';
import { basePath, pagesHref } from '../lib/pages/paths.js';
import { instance } from './instance.svelte.js';
import { CREATE_SPACE, mySpace, sharedSpaces } from './spaces.svelte.js';
import { boardHref, lastBoard, lastBoardAnywhere } from '../boards/links.js';
import { ISSUE_KEYS } from '../lib/issueKeys.js';
import { markAllRead, notifications } from './notifications.svelte.js';

/**
 * @typedef {{ id: string, title: string, group: string, icon?: string, keys?: string, global?: boolean,
 *             keywords?: string, hint?: string, hasKey?: boolean, run: () => void, palette?: boolean, bind?: boolean }} Command
 */

const go = (href) => () => navigate(href);

/** The listed project with this key. */
const listed = (key) => projects.items.find((p) => p.key === key);

/** The board of the project in view (the last one used there), else the last board used anywhere. */
function goToBoard() {
  const key = issueUi.contextProject;
  const last = lastBoardAnywhere();
  if (key) navigate(boardHref(key, lastBoard(key) ?? undefined));
  // Someone else may have used this browser, or your access is gone.
  else if (last && listed(last.project)) navigate(boardHref(last.project, last.board));
  else navigate('/projects');
}

/** The pages of the project in view, also a personal one, or of the last project. */
function goToPages() {
  if (pageUi.space) return navigate(basePath({ space: pageUi.space }));
  const key = issueUi.contextProject || listed(issueUi.lastProject)?.key;
  navigate(key ? pagesHref({ project: key }) : '/projects');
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
    // Without tickets there are no boards here to offer; `g b` still explains why.
    (() => {
      const offered = hasTickets(listed(issueUi.contextProject));
      return { id: 'go-board', title: 'Go to board', group: 'Navigation', icon: 'board', keys: 'g b', keywords: 'kanban scrum sprint', palette: offered, help: offered, run: goToBoard };
    })(),
    (() => {
      const offered = !!pageUi.space || hasPages(listed(issueUi.contextProject));
      return { id: 'go-pages', title: 'Go to pages', group: 'Navigation', icon: 'page', keys: 'g d', keywords: 'documents docs wiki outline', palette: offered, help: offered, run: goToPages };
    })(),
    (() => {
      const mine = mySpace();
      const offered = !!mine || instance.personal_spaces_enabled !== false;
      return { id: 'go-space', title: mine ? 'Go to my personal project' : 'Create my personal project', group: 'Navigation', icon: 'page', keys: 'g m', keywords: 'private pages notes own', palette: offered, help: offered, run: go(mine ? basePath({ space: mine.name }) : CREATE_SPACE) };
    })(),
    { id: 'go-spaces', title: 'Go to personal projects', group: 'Navigation', icon: 'users', keywords: 'personal projects shared with me people pages', run: go('/projects') },
    { id: 'go-explorer', title: 'Go to API explorer', group: 'Navigation', icon: 'api', keys: 'g a', keywords: 'openapi docs endpoints rest', run: go('/explorer') },
    { id: 'go-notifications', title: 'Notifications', group: 'Navigation', icon: 'bell', keys: 'g n', keywords: 'inbox mentions bell alerts unread', hint: notifications.unread ? unreadText(notifications.unread) : undefined, run: go('/notifications') },
    { id: 'notifications-read', title: 'Mark all notifications read', group: 'Actions', icon: 'check', keywords: 'mark all read clear inbox notifications', run: () => markAllRead() },
    { id: 'go-settings', title: 'Go to settings', group: 'Navigation', icon: 'settings', keys: 'g s', keywords: 'profile account preferences', run: go('/settings') },
    { id: 'go-tokens', title: 'Go to API tokens', group: 'Navigation', icon: 'key', keys: 'g t', keywords: 'pat personal access', run: go('/settings/tokens') },
    { id: 'go-security', title: 'Go to password and sessions', group: 'Navigation', icon: 'shield', keywords: 'security sign out devices', run: go('/settings/security') },

    // Hidden from the palette and the ? help when it would be refused; the
    // `c` key stays bound and explains why.
    (() => {
      const allowed = !createIssueRefusal(issueUi.contextProject);
      return { id: 'new-issue', title: 'Create issue', group: 'Actions', icon: 'plus', keys: ISSUE_KEYS.create, keywords: 'new add ticket bug task story', palette: allowed, help: allowed, run: () => openCreateIssue() };
    })(),
    (() => {
      const allowed = !newPageRefusal();
      return { id: 'new-page', title: 'Create page', group: 'Actions', icon: 'page', keys: 'shift+c', keywords: 'new add write document doc wiki', palette: allowed, help: allowed, run: createPageHere };
    })(),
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
    { id: 'sign-out', title: 'Sign out', group: 'Account', icon: 'log-out', keywords: 'logout log out', run: () => signOut('/login') },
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
  hasKey: true,
  keywords: p.is_archived ? `${p.key} archived` : p.key,
  run: go(`/projects/${encodeURIComponent(p.key)}`),
});

/** A palette entry that opens a personal project that someone shared with you. */
const spaceCommand = (s) => ({
  id: `space-${s.id}`,
  title: s.name,
  group: 'Projects',
  icon: 'user',
  hint: ['Personal', s.owner && (s.owner.display_name || s.owner.username)].filter(Boolean).join(' · '),
  keywords: `personal ${s.owner?.username ?? ''} ${s.owner?.display_name ?? ''}`,
  run: go(basePath({ space: s.name })),
});

/**
 * Settings pages of the project in view (or the last one used), for those who
 * can change them: project admins and instance admins. Others would dead-end.
 */
function currentProjectCommands() {
  const key = issueUi.contextProject;
  const p = key && listed(key);
  if (!p || !(p.my_role === 'admin' || session.user?.is_admin)) return [];
  const base = `/projects/${encodeURIComponent(p.key)}/settings`;
  const at = (id, title, icon, href, keywords) => ({ id, title, group: 'This project', icon, hint: p.name, keywords: `project ${p.key} ${keywords}`, run: go(href) });
  const tickets = hasTickets(p);
  // One per settings tab, named like the tab, so "workflow" or "statuses"
  // lands here rather than in the admin console.
  return [
    { ...at('project-settings', `${p.name} settings`, 'settings', base, 'details name description visibility issues tickets pages areas archive export'), hint: p.key },
    tickets && at('project-workflow', 'Project settings: Workflow', 'arrow-right', `${base}/workflow`, 'workflow transitions flow moves'),
    tickets && at('project-statuses', 'Project settings: Statuses', 'layers', `${base}/statuses`, 'statuses status columns states'),
    at('project-members', 'Project settings: Members', 'users', `${base}/members`, 'members people team roles access invite'),
    tickets && at('project-types', 'Project settings: Issue types', 'ticket', `${base}/types`, 'issue types bug task story epic'),
  ].filter(Boolean);
}

/** Commands for the palette: base and context actions, the project in view, plus one entry per project. */
export function paletteCommands(extra = []) {
  // One entry per id: the palette keys its list by id. The first wins, and
  // screens' own commands (in allCommands) come before the generic ones, and are
  // found by the words of those too.
  const byId = new Map();
  for (const c of [...allCommands().filter((c) => c.palette !== false), ...currentProjectCommands(), ...projects.items.map(projectCommand), ...sharedSpaces().map(spaceCommand), ...extra]) {
    const first = byId.get(c.id);
    byId.set(c.id, first ? { ...first, keywords: [first.keywords, c.keywords].filter(Boolean).join(' ') } : c);
  }
  return [...byId.values()];
}
