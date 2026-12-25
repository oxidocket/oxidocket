// SPDX-License-Identifier: MPL-2.0

// Where pages live. Every page screen works on a `Home` and never asks which
// kind it is, so a personal space only has to describe itself here.
import { pageTree } from '../state/pageTrees.svelte.js';
import { projectMeta } from '../state/projectMeta.svelte.js';

/**
 * @typedef {{ base: import('../lib/pages/paths.js').Base, ref: string, name: string, store: any,
 *             canEdit: boolean, mayWrite: boolean, archived: boolean, isAdmin: boolean, project: string }} Home
 *   `ref`: the project as the API takes it; `canEdit`: may change pages now;
 *   `mayWrite`: also while writes are paused; `project`: its key, for mentions
 */

/** The pages of a project. Call it in a `$derived`. @param {string} key @returns {Home} */
export function projectHome(key) {
  const meta = projectMeta(key);
  return {
    base: { project: meta.key },
    ref: meta.key,
    name: meta.project?.name ?? meta.key,
    store: pageTree(meta.key),
    canEdit: meta.canEdit,
    mayWrite: meta.canContribute,
    archived: !!meta.project?.is_archived,
    isAdmin: meta.isAdmin,
    project: meta.key,
  };
}
