// Cross-screen issue UI state: the create dialog, and the project it
// defaults to (the one you're looking at, else the last one you used).
import { projects } from './projects.svelte.js';
import { toast } from './toasts.svelte.js';
import { writesPaused } from './writes.svelte.js';

const LAST_KEY = 'oxidocket.issues.lastProject';

function readLast() {
  try {
    return localStorage.getItem(LAST_KEY) ?? '';
  } catch {
    return '';
  }
}

export const issueUi = $state({
  /** @type {null | { projectKey?: string, parent?: string, statusId?: string, typeId?: string }} */
  create: null,
  /** The project the current screen shows (set by project and issue screens). */
  contextProject: '',
  lastProject: readLast(),
});

/** Open the create-issue dialog. */
export function openCreateIssue(defaults = {}) {
  if (writesPaused()) {
    toast.info('Creating issues is paused while OxiDocket is being maintained.');
    return;
  }
  const key = defaults.projectKey || issueUi.contextProject;
  // In a project you can only view, say so rather than offering another project.
  const here = key && projects.items.find((p) => p.key === key);
  if (here && (here.is_archived || !['member', 'admin'].includes(here.my_role))) {
    toast.info(here.is_archived ? `${here.name} is archived, so it takes no new issues.` : `You can't create issues in ${here.name}: you can only view it.`);
    return;
  }
  if (projects.status === 'ready' && !projects.items.some((p) => !p.is_archived && ['member', 'admin'].includes(p.my_role))) {
    toast.info("You can't create issues yet: you aren't a member of any project.");
    return;
  }
  issueUi.create = { projectKey: key || issueUi.lastProject || '', ...defaults };
}

export function rememberProject(key) {
  issueUi.lastProject = key;
  try {
    localStorage.setItem(LAST_KEY, key);
  } catch {
    /* not persisted */
  }
}
