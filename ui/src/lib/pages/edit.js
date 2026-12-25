// SPDX-License-Identifier: MPL-2.0

// Editing the title and the text of a page together, while others may be
// editing too. An edit remembers the version it started from (its base). Only
// the changed fields are sent, so someone else's new title and your new text
// both survive; you are asked only when both changed the same field.

/** @typedef {{ version: number, title: string, body: string }} Text */

const FIELDS = ['title', 'body'];
const TRIES = 4;

/** @returns {Text} */
export const baseFrom = ({ version, title, body }) => ({ version, title, body });

/** The fields of a draft that differ from its base, as `PATCH` takes them. */
export function changedFields(base, { title, body }) {
  const draft = { title: title.trim(), body };
  return Object.fromEntries(FIELDS.filter((f) => draft[f] !== base[f]).map((f) => [f, draft[f]]));
}

/** The fields both you and they changed since the base, to different texts. */
export function clashes(base, draft, theirs) {
  return Object.entries(changedFields(base, draft))
    .filter(([f, mine]) => theirs[f] !== base[f] && theirs[f] !== mine)
    .map(([f]) => f);
}

/**
 * Go on from their version: your changes stay, except in the fields to `drop`,
 * and everything you did not touch becomes theirs.
 * @returns {{ base: Text, draft: { title: string, body: string } }}
 */
export function rebase(base, draft, theirs, drop = []) {
  const mine = Object.entries(changedFields(base, draft)).filter(([f]) => !drop.includes(f));
  const next = baseFrom(theirs);
  return { base: next, draft: { title: next.title, body: next.body, ...Object.fromEntries(mine) } };
}

/**
 * Save a draft. Resolves to the saved page (null: there was nothing to save),
 * or to `clash`, their page, when only you can decide.
 * @param {(body: any) => Promise<any>} patch @param {Text} base @param {{ title: string, body: string }} draft
 */
export async function savePage(patch, base, draft) {
  const changes = changedFields(base, draft);
  if (!Object.keys(changes).length) return { page: null };
  let { version } = base;
  for (let left = TRIES; ; left--) {
    try {
      return { page: await patch({ version, ...changes }) };
    } catch (e) {
      const theirs = e?.status === 409 && e.problem?.current;
      if (!theirs || !left) throw e;
      if (clashes(base, draft, theirs).length) return { clash: theirs };
      version = theirs.version;
    }
  }
}
