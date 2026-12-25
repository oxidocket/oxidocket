// SPDX-License-Identifier: MPL-2.0

// Project vocabulary shared by every project screen.

/** Visibility values accepted by the API (`private` | `internal`). */
export const VISIBILITY = {
  private: { label: 'Members only', short: 'Members', icon: 'lock' },
  internal: { label: 'Everyone signed on', short: 'Signed-on users', icon: 'user' },
};

/** The visibility a new project starts with: the instance setting (`GET /instance`). */
export const defaultVisibility = (info) => (VISIBILITY[info?.default_project_visibility] ? info.default_project_visibility : 'private');

const warned = new Set();

/** Display info for a visibility value. Unknown values (contract drift) warn once in development. */
export function visibilityOf(v) {
  if (VISIBILITY[v]) return VISIBILITY[v];
  if (import.meta.env?.DEV && !warned.has(v)) {
    warned.add(v);
    console.warn(`Unknown project visibility "${v}"; update VISIBILITY in lib/projects.js.`);
  }
  return { label: v ?? 'Unknown', short: v ?? 'Unknown', icon: 'globe' };
}

/** Project colours: swatches across the hue wheel at similar chroma, so none dominates. */
export const PROJECT_COLORS = ['#3fb889', '#4f8fd8', '#9a6fe0', '#d9594f', '#d9894a', '#d4b13f', '#3fb2c4', '#c86fae'];

/** Why a project key shows nothing. Keys never change, and archived projects still open. */
export const MISSING_PROJECT = 'Check the key in the address, or ask a project admin for access.';

export const ROLE_LABEL = { admin: 'Admin', member: 'Member', viewer: 'Viewer' };

/** Whether a project has tickets (issues, boards, sprints). While they are off, nothing offers them. */
export const hasTickets = (project) => project?.tickets_enabled !== false;

/** Whether a project has pages. While they are off, nothing offers them. */
export const hasPages = (project) => project?.pages_enabled !== false;

/** Whether you can write pages in a project: a member of an active one that has them. */
export const canWritePages = (project) => hasPages(project) && !project.is_archived && ['member', 'admin'].includes(project.my_role);

/** Whether you can create issues in a project: a member of an active one that has tickets. */
export const canCreateIssues = (project) => hasTickets(project) && !project.is_archived && ['member', 'admin'].includes(project.my_role);

/** The body for `POST /projects`: trimmed, with empty optional text left out. */
export function newProjectBody({ name, key, description = '', visibility, color, tickets, pages }) {
  const body = { name: name.trim(), key: key.trim(), visibility, color, tickets_enabled: tickets, pages_enabled: pages };
  const text = description.trim();
  if (text) body.description = text;
  return Object.fromEntries(Object.entries(body).filter(([, v]) => v !== undefined));
}
