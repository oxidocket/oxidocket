// Unsaved Markdown (descriptions, comments) survives a reload, a lost session
// or a lost connection: it is kept in sessionStorage per user, issue and
// field until it is saved or discarded.
//
// Drafts belong to one person. They are cleared on sign-out and whenever a
// different user signs in to the tab, so nobody ever sees someone else's
// unsent text (session.svelte.js calls setDraftOwner / clearAllDrafts).

const PREFIX = 'oxidocket.draft.';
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

/** Remove every draft in this tab (sign-out, account switch). */
export function clearAllDrafts() {
  try {
    const s = storage();
    if (!s) return;
    const doomed = [];
    for (let i = 0; i < s.length; i++) {
      const k = s.key(i);
      if (k?.startsWith(PREFIX)) doomed.push(k);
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
