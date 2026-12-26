// SPDX-License-Identifier: MPL-2.0

// Where pages live. Every page screen works on a `Home` and never asks which
// kind it is, so a personal space only has to describe itself here.
import { pageTree } from '../state/pageTrees.svelte.js';
import { projectMeta } from '../state/projectMeta.svelte.js';
import { isMine, spaceInText, spaceMeta, spaceTitle } from '../state/spaces.svelte.js';

/**
 * @typedef {{ base: import('../lib/pages/paths.js').Base, ref: string, name: string, store: any,
 *             canEdit: boolean, mayWrite: boolean, archived: boolean, isAdmin: boolean, project: string,
 *             space?: any, title?: string, readOnly?: string }} Home
 *   `ref`: the project as the API takes it; `name`: within a sentence; `canEdit`: may change pages now;
 *   `mayWrite`: also while writes are paused; `project`: its key, for mentions;
 *   `space`: set in a personal space, with its `title` as a heading and why it is `readOnly`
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

/** The pages of a personal space, once it is loaded. Call it in a `$derived`. @param {string} name @returns {Home | null} */
export function spaceHome(name) {
  const meta = spaceMeta(name);
  const { space } = meta;
  if (!space) return null;
  return {
    base: { space: space.name },
    ref: space.id,
    name: spaceInText(space),
    title: spaceTitle(space),
    store: pageTree(space.id),
    canEdit: meta.canEdit,
    mayWrite: meta.canContribute,
    archived: false,
    isAdmin: isMine(space) && meta.isAdmin,
    project: space.id,
    space,
    readOnly: meta.readOnly,
  };
}

/** @param {import('../lib/pages/paths.js').Base} base */
export const metaOf = (base) => (base.space ? spaceMeta(base.space) : projectMeta(base.project));
/** @param {import('../lib/pages/paths.js').Base} base */
export const homeOf = (base) => (base.space ? spaceHome(base.space) : projectHome(base.project));
