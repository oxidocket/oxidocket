// SPDX-License-Identifier: MPL-2.0

// How a page is shown where it is only listed: found, linked or mentioned.
// The API describes it as a `PageCard` everywhere.
import { cleanTitle, stripBidi } from '../lib/text.js';
import { projects } from '../state/projects.svelte.js';
import { mySpace, spaceInText, spaceTitle } from '../state/spaces.svelte.js';

/** @typedef {{ id: string, short_id: string, title: string, path: string, project: { id: string, key: string|null, name: string }, space: { name: string }|null, ancestors: { id: string, title: string }[] }} PageCard */

/** @param {{ title: string }} card */
export const titleOf = (card) => cleanTitle(card.title);

/** The project or space a page is in, as a title or within a sentence. @param {Pick<PageCard, 'project'|'space'>} card */
export function homeOf({ project, space }, { inText = false } = {}) {
  const mine = mySpace();
  if (space) return stripBidi((inText ? spaceInText : spaceTitle)(mine?.name === space.name ? mine : space));
  const isShared = projects.items.some((p) => p.name === project.name && p.key !== project.key);
  return stripBidi(isShared ? `${project.name} (${project.key})` : project.name);
}

/** Where a page is: "Operations / Runbooks". Call it where a `$derived` or a template can follow your spaces. @param {PageCard} card */
export function placeOf(card) {
  const above = card.ancestors.map(titleOf);
  const names = above.length > 3 ? [above[0], '…', above.at(-1)] : above;
  return stripBidi([homeOf(card), ...names].join(' / '));
}
