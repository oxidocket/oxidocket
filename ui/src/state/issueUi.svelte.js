// Cross-screen issue UI state: the create dialog, and the project it
// defaults to (the one you're looking at, else the last one you used).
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
  issueUi.create = { projectKey: defaults.projectKey || issueUi.contextProject || issueUi.lastProject || '', ...defaults };
}

export function rememberProject(key) {
  issueUi.lastProject = key;
  try {
    localStorage.setItem(LAST_KEY, key);
  } catch {
    /* not persisted */
  }
}
