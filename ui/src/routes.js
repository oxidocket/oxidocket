// SPDX-License-Identifier: MPL-2.0

// Route table. Each screen is a lazily loaded chunk (route-level code splitting).
// `public` routes render without the app shell and without a session. What
// `visitors` can read, if its project is public, shows to those without access.

/** @type {import('./lib/router.js').RouteDef[]} */
export const routes = [
  { path: '/login', name: 'login', title: 'Sign on', public: true, load: () => import('./routes/Login.svelte') },
  { path: '/signup', name: 'signup', title: 'Create account', public: true, load: () => import('./routes/Signup.svelte') },
  { path: '/invite', name: 'invite', title: 'Accept invitation', public: true, load: () => import('./routes/Invite.svelte') },
  { path: '/', name: 'home', title: 'Home', load: () => import('./routes/Home.svelte') },
  { path: '/projects', name: 'projects', title: 'Projects', load: () => import('./routes/Projects.svelte') },
  { path: '/projects/:key', name: 'project', title: 'Project', visitors: true, load: () => import('./routes/Project.svelte') },
  { path: '/projects/:key/boards/:board?/:tab?', name: 'board', title: 'Board', load: () => import('./routes/Board.svelte') },
  // One screen for every address of a page.
  { path: '/projects/:key/pages/*path', name: 'page', title: 'Pages', visitors: true, load: () => import('./routes/Pages.svelte') },
  { path: '/u/:space/*path', name: 'page', title: 'Personal project', load: () => import('./routes/Pages.svelte') },
  // Leads on to /projects.
  { path: '/u', name: 'projects', title: 'Projects', load: () => import('./routes/Projects.svelte') },
  { path: '/p/:id', name: 'page', title: 'Page', visitors: true, load: () => import('./routes/Pages.svelte') },
  { path: '/projects/:key/settings/:tab?', name: 'projectSettings', title: 'Project settings', load: () => import('./routes/ProjectSettings.svelte') },
  { path: '/search', name: 'search', title: 'Search', load: () => import('./routes/Search.svelte') },
  { path: '/filters/:tab?', name: 'filters', title: 'Filters', load: () => import('./routes/Filters.svelte') },
  { path: '/notifications', name: 'notifications', title: 'Notifications', load: () => import('./routes/Notifications.svelte') },
  { path: '/issues/:key', name: 'issue', title: 'Issue', visitors: true, load: () => import('./routes/Issue.svelte') },
  { path: '/settings/:tab?', name: 'settings', title: 'Settings', load: () => import('./routes/Settings.svelte') },
  { path: '/explorer/:op?', name: 'explorer', title: 'API explorer', load: () => import('./routes/ApiExplorer.svelte') },
  { path: '/admin/:section?/:id?', name: 'admin', title: 'Administration', load: () => import('./routes/admin/Admin.svelte') },
  { path: '*', name: 'notFound', title: 'Not found', load: () => import('./routes/NotFound.svelte') },
];
