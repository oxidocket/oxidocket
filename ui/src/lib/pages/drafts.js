// SPDX-License-Identifier: MPL-2.0

// What someone wrote into a page and did not save, kept in this tab.
import { clearBasedDraft, loadBasedDraft, saveBasedDraft } from '../drafts.js';

const FIELD = 'page';

/** The key of a page that is not created yet; others go by their short id. @param {string} ref the project */
export const newPageKey = (ref) => `new-${ref}`;

/** @typedef {import('./edit.js').Text} Text */

/** @param {string} key @param {{ title: string, body: string }} draft @param {Text} base what it started from */
export const savePageDraft = (key, { title, body }, base) => saveBasedDraft(key, FIELD, JSON.stringify({ title, body }), base);
export const clearPageDraft = (key) => clearBasedDraft(key, FIELD);

/** @param {string} key @returns {{ title: string, body: string, base: Text } | null} */
export function loadPageDraft(key) {
  const found = loadBasedDraft(key, FIELD);
  try {
    return found && { ...JSON.parse(found.text), base: found.base };
  } catch {
    return null;
  }
}
