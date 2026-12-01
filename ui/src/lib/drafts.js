// Unsaved Markdown (descriptions, comments) survives a reload, a lost session
// or a lost connection: it is kept in sessionStorage per issue and field
// until it is saved or discarded. Tab-scoped on purpose, so drafts never
// leak to another person using the same browser later.

const key = (issueKey, field) => `oxidocket.draft.${String(issueKey).toUpperCase()}.${field}`;

export function saveDraft(issueKey, field, text) {
  try {
    if (text?.trim()) sessionStorage.setItem(key(issueKey, field), text);
    else sessionStorage.removeItem(key(issueKey, field));
  } catch {
    /* storage unavailable: drafts just won't survive */
  }
}

/** @returns {string|null} */
export function loadDraft(issueKey, field) {
  try {
    return sessionStorage.getItem(key(issueKey, field));
  } catch {
    return null;
  }
}

export function clearDraft(issueKey, field) {
  try {
    sessionStorage.removeItem(key(issueKey, field));
  } catch {
    /* nothing to clear */
  }
}
