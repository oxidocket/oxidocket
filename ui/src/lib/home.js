// SPDX-License-Identifier: MPL-2.0

// Home: what to work on, and the first steps. Pure; see home.test.js.

/**
 * The "Get set up" steps that apply to this person. "Create a project" is
 * only offered to someone with no project to work in: members and viewers of
 * existing projects never see it (not even as "done").
 * Instance admins also get the instance's first steps (`admin`: what is
 * known about it; null counts are unknown, so not done). "Make it yours" is
 * done once the theme preference differs from the instance default, however
 * it was set (Settings, the API), or after picking one here.
 * @param {{ hasProjects: boolean, prefs: Record<string, any>, tokenCount: number|null, defaultTheme?: string,
 *           admin?: { userCount: number|null, providerCount: number|null, branded: boolean } | null }} s
 */
export function setupSteps({ hasProjects, prefs, tokenCount, defaultTheme = 'dark', admin = null }) {
  return [
    ...(admin
      ? [
          { id: 'invite', title: 'Invite your team', body: 'Create accounts, or let people sign up from allowed email domains.', done: (admin.userCount ?? 0) > 1 },
          { id: 'signin', title: 'Connect sign-on', body: 'Let people use your company accounts: OIDC, SAML or LDAP.', done: (admin.providerCount ?? 0) > 0 },
          { id: 'branding', title: 'Brand the instance', body: 'Its name and logo appear on the sign-on page and in the sidebar.', done: !!admin.branded },
        ]
      : []),
    ...(hasProjects ? [] : [{ id: 'project', title: 'Create your first project', body: 'Projects hold issues, boards and sprints. Give it a short key like OXI. If your team already has one, ask an admin to add you.', done: false }]),
    { id: 'shortcuts', title: 'Learn three shortcuts', body: 'Press ⌘K or Ctrl-K for anything, g then p for projects, and ? for the rest.', done: !!prefs.seen_shortcuts },
    { id: 'theme', title: 'Make it yours', body: 'Dark is the default. Light and system themes are one click away.', done: !!prefs.picked_theme || (!!prefs.theme && prefs.theme !== defaultTheme) },
    { id: 'token', title: 'Script it with the API', body: 'Everything here is an API call. Create a token to automate your workflow.', done: !!tokenCount },
  ];
}

const CATEGORY_ORDER = { in_progress: 0, todo: 1 };

/**
 * Open issues grouped by status: work in progress first, then to do. Statuses
 * of the same name in different projects are one group.
 * @param {any[]} issues as the search API returns them, in the order to show
 * @returns {Array<{ key: string, name: string, category: string, color?: string, count: number, issues: any[] }>}
 */
export function groupMyWork(issues) {
  const groups = new Map();
  for (const i of issues) {
    const s = i.status;
    if (!s || !(s.category in CATEGORY_ORDER)) continue;
    const key = `${s.category}:${s.name.toLowerCase()}`;
    if (!groups.has(key)) groups.set(key, { key, name: s.name, category: s.category, color: s.color, count: 0, issues: [] });
    const g = groups.get(key);
    g.issues.push(i);
    g.count += 1;
  }
  return [...groups.values()].sort((a, b) => CATEGORY_ORDER[a.category] - CATEGORY_ORDER[b.category]);
}

/**
 * My work's groups from status facets (GET /search/facets: every status with
 * its exact count) and the issues loaded so far, which fill each group.
 * Work in progress first, then the biggest; done statuses are left out.
 * @param {Array<{ name: string, category: string, color?: string, count: number }>} facets
 * @param {any[]} issues
 */
export function myWorkGroups(facets, issues) {
  const loaded = new Map(groupMyWork(issues).map((g) => [g.key, g.issues]));
  return facets
    .filter((f) => f.category in CATEGORY_ORDER)
    .map((f) => {
      const key = `${f.category}:${f.name.toLowerCase()}`;
      return { key, name: f.name, category: f.category, color: f.color, count: f.count, issues: loaded.get(key) ?? [] };
    })
    .sort((a, b) => CATEGORY_ORDER[a.category] - CATEGORY_ORDER[b.category] || b.count - a.count);
}

/**
 * The project the create-issue dialog starts with: the one asked for, else
 * the one on screen, else the last one you created in, else the project of
 * the issue you viewed last; only projects you can create in.
 * @param {{ requested?: string, context?: string, last?: string, recent?: string, creatable: Array<{ key: string }> }} s
 */
export function pickCreateProject({ requested, context, last, recent, creatable }) {
  const ok = (k) => !!k && creatable.some((p) => p.key === k);
  return [requested, context, last, recent].find(ok) ?? creatable[0]?.key ?? '';
}
