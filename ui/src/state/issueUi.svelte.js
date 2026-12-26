// SPDX-License-Identifier: MPL-2.0

// Cross-screen issue UI state: the create dialog, and the project it
// defaults to (the one you're looking at, else the last one you used).
import { onForget } from '../lib/forget.js';
import { projects } from './projects.svelte.js';
import { toast } from './toasts.svelte.js';
import { writesPaused, WRITES_PAUSED } from './instance.svelte.js';
import { nav } from './nav.svelte.js';
import { canCreateIssues, hasTickets } from '../lib/projects.js';

// Screens that belong to one project (and set `contextProject`).
const PROJECT_SCREENS = new Set(['project', 'projectSettings', 'board', 'issue', 'page']);

/** The project of the screen you are on, if it belongs to one (never a stale one from earlier). */
export const currentProject = () => (PROJECT_SCREENS.has(nav.route?.name) ? issueUi.contextProject : '');

const LAST_KEY = 'oxidocket.issues.lastProject';

function readLast() {
  try {
    return localStorage.getItem(LAST_KEY) ?? '';
  } catch {
    return '';
  }
}

export const issueUi = $state({
  /** @type {null | { projectKey?: string, parent?: string, statusId?: string, typeId?: string,
   *   summary?: string, description?: string, from?: { key: string|null, name: string }, oncreated?: (issue: any) => void }} */
  create: null,
  /** The project the current screen shows (set by project and issue screens). */
  contextProject: '',
  lastProject: readLast(),
});

onForget(() => {
  Object.assign(issueUi, { create: null, contextProject: '', lastProject: '' });
  try {
    localStorage.removeItem(LAST_KEY);
  } catch {
    /* nothing kept */
  }
});

/**
 * Why creating an issue (in project `key`, or anywhere) isn't possible, or
 * null when it is. The single source for every path that offers creation:
 * the `c` key and buttons explain with it, and the palette hides the command.
 */
export function createIssueRefusal(key) {
  // In a project you can only view, say so rather than offering another project.
  const here = key && projects.items.find((p) => p.key === key);
  if (here && !hasTickets(here)) return `Tickets are off in ${here.name}, so it takes no issues.`;
  if (here && !canCreateIssues(here)) {
    return here.is_archived ? `${here.name} is archived, so it takes no new issues.` : `You can't create issues in ${here.name}: you can only view it.`;
  }
  if (projects.status === 'ready' && !projects.items.some(canCreateIssues)) {
    return "You can't create issues yet: you aren't a member of any project.";
  }
  return null;
}

/**
 * Open the create-issue dialog. `from`: the project or space that the summary
 * and description are from; into another one they go only if you choose it.
 */
export function openCreateIssue(defaults = {}) {
  if (writesPaused()) {
    toast.info(WRITES_PAUSED, { claim: true });
    return;
  }
  const key = defaults.from ? '' : defaults.projectKey || currentProject();
  const refusal = createIssueRefusal(key);
  if (refusal) {
    toast.info(refusal);
    return;
  }
  // The dialog picks: this project, else the last one you created in (see pickCreateProject).
  issueUi.create = { ...defaults, projectKey: key || '' };
}

export function rememberProject(key) {
  issueUi.lastProject = key;
  try {
    localStorage.setItem(LAST_KEY, key);
  } catch {
    /* not persisted */
  }
}
