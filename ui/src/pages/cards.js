// SPDX-License-Identifier: MPL-2.0

// How a page is shown where it is only listed: found, linked or mentioned.
// The API describes it as a `PageCard` everywhere.
import { stripBidi } from '../lib/text.js';
import { mySpace, spaceTitle } from '../state/spaces.svelte.js';

/** @typedef {{ id: string, short_id: string, title: string, path: string, project: { id: string, key: string|null, name: string }, space: { name: string }|null, ancestors: { id: string, title: string }[] }} PageCard */

/** @param {{ title: string }} card */
export const titleOf = (card) => stripBidi(card.title);

/** Where a page is: "Operations / Runbooks". Call it where a `$derived` or a template can follow your spaces. @param {PageCard} card */
export function placeOf(card) {
  const mine = mySpace();
  const home = card.space ? spaceTitle(mine?.name === card.space.name ? mine : card.space) : card.project.name;
  const above = card.ancestors.map((a) => a.title);
  const names = above.length > 3 ? [above[0], '…', above.at(-1)] : above;
  return stripBidi([home, ...names].join(' / '));
}
