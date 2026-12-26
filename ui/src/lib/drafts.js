// SPDX-License-Identifier: MPL-2.0

// Unsaved Markdown (descriptions, comments) survives a reload, a lost session
// or a lost connection: it is kept in sessionStorage per user, issue and
// field until it is saved or discarded.
//
// Drafts belong to one person. They are cleared on sign-out and whenever a
// different user signs in to the tab, so nobody ever sees someone else's
// unsent text (session.svelte.js calls setDraftOwner / clearAllDrafts).

const PREFIX = 'oxidocket.draft.';
/** Other things that are kept for the person, not a text that waits to be saved. */
const KEPT = 'oxidocket.kept.';
const OWNER = 'oxidocket.draftOwner';
let owner = null;

const key = (issueKey, field) => `${PREFIX}${owner}.${String(issueKey).toUpperCase()}.${field}`;

function storage() {
  try {
    return globalThis.sessionStorage ?? null;
  } catch {
    return null;
  }
}

/** Remove every draft in this tab and what else is kept for the person (sign-out, account switch). */
export function clearAllDrafts() {
  try {
    const s = storage();
    if (!s) return;
    const doomed = [];
    for (let i = 0; i < s.length; i++) {
      const k = s.key(i);
      if (k?.startsWith(PREFIX) || k?.startsWith(KEPT)) doomed.push(k);
    }
    doomed.forEach((k) => s.removeItem(k));
  } catch {
    /* nothing stored */
  }
}

/**
 * The signed-in user (null when signed out). Another user than the one the
 * drafts were written by clears them; the same user (re-authentication)
 * keeps them.
 */
export function setDraftOwner(userId) {
  try {
    const previous = storage()?.getItem(OWNER);
    if (previous && previous !== userId) clearAllDrafts();
    if (userId) storage()?.setItem(OWNER, userId);
    else storage()?.removeItem(OWNER);
  } catch {
    /* storage unavailable */
  }
  owner = userId ?? null;
}

export function saveDraft(issueKey, field, text) {
  if (!owner) return;
  try {
    if (text?.trim()) storage()?.setItem(key(issueKey, field), text);
    else storage()?.removeItem(key(issueKey, field));
  } catch {
    /* storage unavailable: drafts just won't survive */
  }
}

/** @returns {string|null} */
export function loadDraft(issueKey, field) {
  if (!owner) return null;
  try {
    return storage()?.getItem(key(issueKey, field)) ?? null;
  } catch {
    return null;
  }
}

export function clearDraft(issueKey, field) {
  if (!owner) return;
  try {
    storage()?.removeItem(key(issueKey, field));
  } catch {
    /* nothing to clear */
  }
}

/**
 * Keep something for the person in this tab, also over a reload, and no longer
 * than drafts: the next person never sees it. Null removes it.
 */
export function keepForPerson(name, text) {
  if (!owner) return;
  try {
    if (text === null) storage()?.removeItem(KEPT + name);
    else storage()?.setItem(KEPT + name, text);
  } catch {
    /* storage unavailable: it just won't survive */
  }
}

/** @returns {string|null} */
export function keptForPerson(name) {
  try {
    return owner ? (storage()?.getItem(KEPT + name) ?? null) : null;
  } catch {
    return null;
  }
}

// A draft that remembers the version it was based on (`{ updatedAt, text }`),
// so a restored draft can still detect changes made since it started.
const baseField = (field) => `${field}-base`;

export function saveBasedDraft(issueKey, field, text, base) {
  saveDraft(issueKey, field, text);
  saveDraft(issueKey, baseField(field), JSON.stringify(base));
}

/** @returns {{ text: string, base: { updatedAt: string, text: string } } | null} */
export function loadBasedDraft(issueKey, field) {
  const text = loadDraft(issueKey, field);
  try {
    const base = JSON.parse(loadDraft(issueKey, baseField(field)) ?? 'null');
    return text !== null && base ? { text, base } : null;
  } catch {
    return null;
  }
}

export function clearBasedDraft(issueKey, field) {
  clearDraft(issueKey, field);
  clearDraft(issueKey, baseField(field));
}
